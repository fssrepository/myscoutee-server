package service

import (
	"bytes"
	"context"
	"encoding/xml"
	"errors"
	"io"
	"net"
	"net/http"
	"net/url"
	"regexp"
	"strconv"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	integrations "github.com/fssrepository/myscoutee-base/server/go/domain/integrations/service"
	"go.mongodb.org/mongo-driver/v2/bson"
	"os"
	"strings"
)

func ValidExchangeSource(raw string, demo bool) bool {
	if raw == "" {
		return true
	}
	u, err := url.Parse(raw)
	if err != nil || u.Hostname() == "" || u.User != nil || strings.ContainsAny(raw, "# \\") {
		return false
	}
	restricted, dev := exchangeHosts(u, demo)
	return (!restricted || dev) && (u.Scheme == "https" || dev && u.Scheme == "http")
}
func exchangeHosts(u *url.URL, demo bool) (bool, bool) {
	hosts, configured := os.LookupEnv("PAYMENT_EXCHANGE_RATE_DEVELOPMENT_HOSTS")
	if !configured && os.Getenv("SPRING_PROFILES_ACTIVE") == "dev" {
		hosts = "payment-simulator"
	}
	restricted, dev := false, false
	for _, host := range strings.Split(hosts, ",") {
		if h := strings.TrimSpace(host); h != "" {
			restricted = true
			dev = dev || strings.EqualFold(h, u.Hostname())
		}
	}
	if demo {
		origin, err := url.Parse(strings.TrimSpace(os.Getenv("PAYMENT_SIMULATOR_BASE_URL")))
		dev = dev || err == nil && u.Scheme == origin.Scheme && u.Host == origin.Host
	}
	return restricted, dev
}

var invalidExchange = errors.New("invalid exchange-rate source")

const exchangeLimit = 1 << 20

func fetchExchangeRates(ctx context.Context, raw string, demo bool) ([]bson.M, error) {
	raw = strings.TrimSpace(raw)
	if raw == "" || !ValidExchangeSource(raw, demo) {
		return nil, invalidExchange
	}
	ctx, cancel := context.WithTimeout(ctx, 8*time.Second)
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, raw, nil)
	if err != nil {
		return nil, err
	}
	dialer := net.Dialer{Timeout: 3 * time.Second}
	transport := &http.Transport{DisableKeepAlives: true, DialContext: dialer.DialContext}
	if _, dev := exchangeHosts(req.URL, demo); !dev {
		// Resolve once. Dial only addresses that passed the public address check.
		ips, err := net.DefaultResolver.LookupNetIP(ctx, "ip", req.URL.Hostname())
		if err != nil || len(ips) == 0 {
			return nil, invalidExchange
		}
		for _, ip := range ips {
			if !integrations.PublicAddress(ip) {
				return nil, invalidExchange
			}
		}
		transport.DialContext = func(ctx context.Context, network, addr string) (net.Conn, error) {
			_, port, err := net.SplitHostPort(addr)
			if err != nil {
				return nil, err
			}
			for _, ip := range ips {
				var conn net.Conn
				conn, err = dialer.DialContext(ctx, network, net.JoinHostPort(ip.String(), port))
				if err == nil {
					return conn, nil
				}
			}
			return nil, err
		}
	}
	client := http.Client{Transport: transport, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	res, err := client.Do(req)
	if err != nil {
		return nil, err
	}
	defer res.Body.Close()
	if res.StatusCode != http.StatusOK {
		return nil, invalidExchange
	}
	data, err := io.ReadAll(io.LimitReader(res.Body, exchangeLimit+1))
	if err != nil || len(data) > exchangeLimit {
		return nil, invalidExchange
	}
	return parseExchangeRates(data, req.URL.Hostname(), time.Now().UTC())
}

var decimalRate = regexp.MustCompile("^[+]?([0-9]*)(?:[.]([0-9]*))?(?:[eE]([+-]?[0-9]+))?$")

// Preserve BigDecimal scale, including trailing zeros. Bound exponent expansion.
func plainRate(raw string) string {
	parts := decimalRate.FindStringSubmatch(raw)
	if parts == nil {
		return ""
	}
	digits := strings.TrimLeft(parts[1]+parts[2], "0")
	if len(digits) == 0 || len(digits) > 24 {
		return ""
	}
	scale := len(parts[2])
	if parts[3] != "" {
		exp, err := strconv.ParseInt(parts[3], 10, 32)
		if err != nil {
			return ""
		}
		scale -= int(exp)
	}
	if scale > 16 || scale < -24 {
		return ""
	}
	if scale <= 0 {
		return digits + strings.Repeat("0", -scale)
	}
	if scale >= len(digits) {
		return "0." + strings.Repeat("0", scale-len(digits)) + digits
	}
	at := len(digits) - scale
	return digits[:at] + "." + digits[at:]
}

func parseExchangeRates(data []byte, host string, now time.Time) ([]bson.M, error) {
	decoder := xml.NewDecoder(bytes.NewReader(data))
	var rows []bson.M
	var rates bson.M
	depth, dayDepth := 0, 0
	root := false
	for {
		token, err := decoder.Token()
		if err == io.EOF {
			break
		}
		if err != nil {
			return nil, err
		}
		switch node := token.(type) {
		case xml.Directive:
			return nil, invalidExchange
		case xml.CharData:
			if depth == 0 && len(bytes.TrimSpace(node)) != 0 {
				return nil, invalidExchange
			}
		case xml.StartElement:
			if depth == 0 && root {
				return nil, invalidExchange
			}
			root = true
			depth++
			if node.Name.Local != "Cube" {
				continue
			}
			attrs := map[string]string{}
			for _, a := range node.Attr {
				if a.Name.Space == "" {
					if _, ok := attrs[a.Name.Local]; ok {
						return nil, invalidExchange
					}
					attrs[a.Name.Local] = a.Value
				}
			}
			if day, ok := attrs["time"]; ok {
				date, err := time.Parse(time.DateOnly, day)
				if err != nil || date.After(now) || dayDepth != 0 || len(rows) >= 400 {
					return nil, invalidExchange
				}
				dayDepth = depth
				rates = bson.M{}
				rows = append(rows, bson.M{"_id": day, "source": host, "fetchedAt": util.ISO(now), "rates": rates})
			} else if dayDepth != 0 {
				code, rate := attrs["currency"], plainRate(attrs["rate"])
				if !currencyCode.MatchString(code) || rate == "" || rates[code] != nil {
					return nil, invalidExchange
				}
				rates[code] = rate
			}
		case xml.EndElement:
			if depth == dayDepth {
				if len(rates) == 0 {
					return nil, invalidExchange
				}
				dayDepth = 0
			}
			depth--
		}
	}
	if depth != 0 || len(rows) == 0 {
		return nil, invalidExchange
	}
	return rows, nil
}
