package service

import (
	"bytes"
	media "github.com/fssrepository/myscoutee-base/server/go/domain/media/api"
	"golang.org/x/net/html"
	"golang.org/x/net/html/atom"
	"strings"
)

// Match the article editor's relaxed HTML policy plus the extra figure,
// section, anchor and class attributes accepted by the Java service.
func ideaTag(tag string) bool {
	switch tag {
	case "a", "b", "blockquote", "br", "caption", "cite", "code", "col", "colgroup", "dd", "div", "dl", "dt", "em", "h1", "h2", "h3", "h4", "h5", "h6", "i", "img", "li", "ol", "p", "pre", "q", "small", "span", "strike", "strong", "sub", "sup", "table", "tbody", "td", "tfoot", "th", "thead", "tr", "u", "ul", "section", "article", "figure", "figcaption":
		return true
	}
	return false
}
func ideaBlock(tag string) bool {
	switch tag {
	case "article", "blockquote", "br", "caption", "colgroup", "dd", "div", "dl", "dt", "figure", "figcaption", "h1", "h2", "h3", "h4", "h5", "h6", "li", "ol", "p", "pre", "section", "table", "tbody", "td", "tfoot", "th", "thead", "tr", "ul":
		return true
	}
	return false
}

func ideaAttribute(tag, key string) bool {
	if key == "class" {
		return true
	}
	switch tag {
	case "a":
		return key == "href" || key == "title" || key == "target" || key == "rel"
	case "blockquote":
		return key == "cite"
	case "col":
		return key == "span" || key == "width"
	case "colgroup":
		return key == "span" || key == "width"
	case "img":
		return key == "align" || key == "alt" || key == "height" || key == "src" || key == "title" || key == "width"
	case "ol":
		return key == "start" || key == "type"
	case "q":
		return key == "cite"
	case "table":
		return key == "summary" || key == "width"
	case "td":
		return key == "abbr" || key == "axis" || key == "colspan" || key == "rowspan" || key == "width"
	case "th":
		return key == "abbr" || key == "axis" || key == "colspan" || key == "rowspan" || key == "scope" || key == "width"
	case "ul":
		return key == "type"
	}
	return false
}
func ideaURL(tag, value string, help bool) bool {
	clean := strings.TrimSpace(value)
	if strings.IndexFunc(clean, func(r rune) bool { return r < 32 || r == 127 }) >= 0 {
		return false
	}
	i := strings.IndexAny(clean, ":/?#")
	if i < 0 || clean[i] != ':' {
		return !help
	}
	scheme := strings.ToLower(clean[:i])
	return scheme == "http" || scheme == "https" || tag == "a" && (scheme == "mailto" || scheme == "ftp") || tag == "img" && (scheme == "data" || help && scheme == "blob")
}

var articleText = strings.NewReplacer("&", "&amp;", "<", "&lt;", ">", "&gt;", "\u00a0", "&nbsp;")
var articleAttr = strings.NewReplacer("&", "&amp;", "\"", "&quot;", "<", "&lt;", ">", "&gt;", "\u00a0", "&nbsp;")

func cleanIdeaHTML(value string, removed map[string]string) (string, string, error) {
	return cleanContentHTML(value, removed, false)
}

// Help accepts editor blob URLs, without building an article excerpt.
func CleanHelpHTML(value string) (string, error) {
	clean, _, err := cleanContentHTML(value, nil, true)
	return clean, err
}

func cleanContentHTML(value string, removed map[string]string, help bool) (string, string, error) {
	value = strings.TrimSpace(value)
	if value == "" {
		return "", "", nil
	}
	nodes, err := html.ParseFragment(strings.NewReader(value), &html.Node{Type: html.ElementNode, Data: "body", DataAtom: atom.Body})
	if err != nil {
		return "", "", err
	}
	var output bytes.Buffer
	var text strings.Builder
	var visit func(*html.Node)
	visit = func(n *html.Node) {
		if n.Type == html.TextNode {
			_, _ = articleText.WriteString(&output, n.Data)
			if !help {
				text.WriteString(n.Data)
			}
			return
		}
		if n.Type != html.ElementNode || n.Namespace != "" {
			return
		}
		tag := n.Data
		switch tag {
		case "script", "style", "template", "noscript":
			return
		}
		if len(removed) > 0 && (tag == "img" || tag == "a") {
			var ref string
			for _, attr := range n.Attr {
				if tag == "img" && attr.Key == "src" || tag == "a" && attr.Key == "href" {
					ref = attr.Val
					break
				}
			}
			if tag == "img" && strings.TrimSpace(ref) == "" || removed[media.ManagedImageSetGroupKey(ref)] != "" {
				return
			}
		}
		allowed, block := ideaTag(tag), !help && ideaBlock(tag)
		start := output.Len()
		if block {
			text.WriteByte(' ')
		}
		if allowed {
			output.WriteByte('<')
			output.WriteString(tag)
			for _, a := range n.Attr {
				key := a.Key
				if a.Namespace != "" || !ideaAttribute(tag, key) {
					continue
				}
				if (key == "src" || key == "href" || key == "cite") && !ideaURL(tag, a.Val, help) {
					continue
				}
				output.WriteByte(' ')
				output.WriteString(key)
				output.WriteString("=\"")
				_, _ = articleAttr.WriteString(&output, a.Val)
				output.WriteByte('"')
			}
			output.WriteByte('>')
		}
		content := output.Len()
		for ch := n.FirstChild; ch != nil; ch = ch.NextSibling {
			visit(ch)
		}
		if allowed && tag != "img" && tag != "br" && tag != "col" {
			if len(removed) > 0 && tag == "figure" && len(bytes.TrimSpace(output.Bytes()[content:])) == 0 {
				output.Truncate(start)
				return
			}
			output.WriteString("</")
			output.WriteString(tag)
			output.WriteByte('>')
		}
		if block {
			text.WriteByte(' ')
		}
	}
	for _, n := range nodes {
		visit(n)
	}
	return strings.TrimSpace(output.String()), text.String(), nil
}
