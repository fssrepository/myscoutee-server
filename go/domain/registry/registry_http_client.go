package registry

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"github.com/fssrepository/myscoutee-server/go/domain/registry/config"
	"io"
	"net"
	"net/http"
	"net/url"
	"regexp"
	"strconv"
	"strings"
)

type HTTPError struct {
	Status        int
	Code, Message string
}

func (e *HTTPError) Error() string { return e.Code }

type Client struct {
	Config config.Registry
	http   *http.Client
}

var versionPattern = regexp.MustCompile("[^A-Za-z0-9._-]")

func Origin(value string) (string, error) {
	value = strings.TrimSpace(value)
	u, err := url.Parse(value)
	if err != nil || u.Hostname() == "" || u.User != nil || strings.ContainsAny(value, "?#\\") || u.EscapedPath() != "" && u.EscapedPath() != "/" || u.Scheme != "http" && u.Scheme != "https" {
		return "", errors.New("invalid registry origin")
	}
	return strings.TrimSuffix(value, "/"), nil
}

func NewClient(c config.Registry) (*Client, error) {
	if !c.Enabled || !c.OutboundAllowed {
		return nil, errors.New("registry egress disabled")
	}
	origin, err := Origin(c.BaseURL)
	if err != nil {
		return nil, err
	}
	u, _ := url.Parse(origin)
	if u.Scheme == "http" {
		host := u.Hostname()
		allowed := strings.EqualFold(host, "localhost") || net.ParseIP(host).IsLoopback()
		for _, name := range strings.Split(c.HTTPHosts, ",") {
			allowed = allowed || strings.EqualFold(host, strings.TrimSpace(name))
		}
		if !allowed || !c.AllowHTTP {
			return nil, errors.New("registry requires HTTPS")
		}
	}
	c.BaseURL = origin
	transport := http.DefaultTransport.(*http.Transport).Clone()
	transport.Proxy = nil
	transport.DisableCompression = true
	transport.DialContext = (&net.Dialer{Timeout: c.ConnectTimeout}).DialContext
	return &Client{c, &http.Client{Transport: transport, Timeout: c.RequestTimeout, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}}, nil
}

func (c *Client) Close() { c.http.CloseIdleConnections() }

func (c *Client) request(ctx context.Context, path string, payload, out any) error {
	method := http.MethodGet
	var body io.Reader
	if payload != nil {
		data, err := json.Marshal(payload)
		if err != nil {
			return err
		}
		method, body = http.MethodPost, bytes.NewReader(data)
	}
	req, err := http.NewRequestWithContext(ctx, method, c.Config.BaseURL+path, body)
	if err != nil {
		return err
	}
	if payload != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	req.Header.Set("Accept", "application/json")
	req.Header.Set("User-Agent", "myscoutee-backend/"+versionPattern.ReplaceAllString(c.Config.SoftwareVersion, "_"))
	resp, err := c.http.Do(req)
	unavailable := &HTTPError{Code: "registry_unavailable"}
	if err != nil {
		return unavailable
	}
	defer resp.Body.Close()
	data, err := io.ReadAll(io.LimitReader(resp.Body, int64(c.Config.MaxResponseBytes)+1))
	if err != nil {
		return unavailable
	}
	status := resp.StatusCode
	if len(data) > c.Config.MaxResponseBytes {
		return &HTTPError{Status: status, Code: "registry_response_too_large"}
	}
	if status < 200 || status >= 300 {
		var v struct {
			Error struct{ Code, Message string }
		}
		if json.Unmarshal(data, &v) == nil && strings.TrimSpace(v.Error.Code) != "" {
			return &HTTPError{status, strings.TrimSpace(v.Error.Code), strings.TrimSpace(v.Error.Message)}
		}
		return &HTTPError{Status: status, Code: "registry_http_" + strconv.Itoa(status)}
	}
	if !strings.HasPrefix(strings.ToLower(resp.Header.Get("Content-Type")), "application/json") {
		return &HTTPError{Status: status, Code: "registry_invalid_content_type"}
	}
	if bytes.Equal(bytes.TrimSpace(data), []byte("null")) || json.Unmarshal(data, out) != nil {
		return unavailable
	}
	return nil
}
