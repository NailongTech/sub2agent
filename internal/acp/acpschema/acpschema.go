// Package acpschema checks ACP messages against the protocol's published
// JSON Schema at the pinned upstream revision (dev-docs/spec.md §13.5).
// It exists for tests and conformance fixtures: production code never
// imports it, so the schemas are not linked into the binaries.
//
// The validator implements the subset of JSON Schema 2020-12 the pinned
// schemas use: $ref (JSON pointer and $anchor), allOf, anyOf, oneOf, not,
// if/then/else, type, const, enum, properties, required,
// additionalProperties, items, propertyNames, min/maxItems,
// min/maxLength, minimum, maximum and pattern. Annotations (description,
// default, format, discriminator, x-*) are ignored. unevaluatedProperties
// is ignored, so a schema using it validates more loosely than upstream.
package acpschema

import (
	"bytes"
	"embed"
	"encoding/json"
	"fmt"
	"math"
	"reflect"
	"regexp"
	"sort"
	"strings"
)

//go:embed schema
var files embed.FS

// Pin is the upstream agent-client-protocol commit the schemas come from.
func Pin() string {
	b, _ := files.ReadFile("schema/PIN")
	return strings.TrimSpace(string(b))
}

// Meta is a version's method table (schema/vN/meta.json).
type Meta struct {
	Version         int               `json:"version"`
	AgentMethods    map[string]string `json:"agentMethods"`
	ClientMethods   map[string]string `json:"clientMethods"`
	ProtocolMethods map[string]string `json:"protocolMethods"`
}

// HasAgentMethod reports whether method is an agent-side method.
func (m Meta) HasAgentMethod(method string) bool { return hasValue(m.AgentMethods, method) }

// HasClientMethod reports whether method is a client-side method.
func (m Meta) HasClientMethod(method string) bool { return hasValue(m.ClientMethods, method) }

func hasValue(m map[string]string, v string) bool {
	for _, x := range m {
		if x == v {
			return true
		}
	}
	return false
}

// Schema is one protocol version's schema.
type Schema struct {
	Version int
	Meta    Meta
	root    any
	anchors map[string]any
}

// Load reads the pinned schema of ACP version 1 or 2.
func Load(version int) (*Schema, error) {
	dir := fmt.Sprintf("schema/v%d/", version)
	raw, err := files.ReadFile(dir + "schema.json")
	if err != nil {
		return nil, fmt.Errorf("acp schema v%d: %w", version, err)
	}
	s := &Schema{Version: version, anchors: map[string]any{}}
	if err := decode(raw, &s.root); err != nil {
		return nil, err
	}
	mraw, err := files.ReadFile(dir + "meta.json")
	if err != nil {
		return nil, err
	}
	if err := json.Unmarshal(mraw, &s.Meta); err != nil {
		return nil, err
	}
	s.indexAnchors(s.root)
	return s, nil
}

func decode(raw []byte, v *any) error {
	d := json.NewDecoder(bytes.NewReader(raw))
	d.UseNumber()
	return d.Decode(v)
}

func (s *Schema) indexAnchors(n any) {
	switch t := n.(type) {
	case map[string]any:
		if a, ok := t["$anchor"].(string); ok {
			s.anchors[a] = t
		}
		for _, v := range t {
			s.indexAnchors(v)
		}
	case []any:
		for _, v := range t {
			s.indexAnchors(v)
		}
	}
}

// Defs lists the top-level definition names.
func (s *Schema) Defs() []string {
	defs, _ := s.root.(map[string]any)["$defs"].(map[string]any)
	out := make([]string, 0, len(defs))
	for k := range defs {
		out = append(out, k)
	}
	sort.Strings(out)
	return out
}

// Validate checks a JSON document against the named top-level definition
// (e.g. "InitializeResponse"). The error lists every violation found.
func (s *Schema) Validate(def string, doc []byte) error {
	node, err := s.resolve("#/$defs/" + def)
	if err != nil {
		return err
	}
	var v any
	if err := decode(doc, &v); err != nil {
		return fmt.Errorf("decode: %w", err)
	}
	var errs []string
	s.check(node, v, "$", &errs, 0)
	if len(errs) > 0 {
		return fmt.Errorf("%s does not match v%d schema:\n  %s", def, s.Version, strings.Join(errs, "\n  "))
	}
	return nil
}

func (s *Schema) resolve(ref string) (any, error) {
	if !strings.HasPrefix(ref, "#") {
		return nil, fmt.Errorf("external $ref %q", ref)
	}
	frag := ref[1:]
	if frag != "" && !strings.HasPrefix(frag, "/") {
		if a, ok := s.anchors[frag]; ok {
			return a, nil
		}
		return nil, fmt.Errorf("unknown anchor %q", ref)
	}
	n := s.root
	for _, part := range strings.Split(strings.TrimPrefix(frag, "/"), "/") {
		if part == "" {
			continue
		}
		part = strings.NewReplacer("~1", "/", "~0", "~").Replace(part)
		m, ok := n.(map[string]any)
		if !ok {
			return nil, fmt.Errorf("bad $ref %q", ref)
		}
		if n, ok = m[part]; !ok {
			return nil, fmt.Errorf("unknown $ref %q", ref)
		}
	}
	return n, nil
}

func (s *Schema) valid(node, v any, depth int) bool {
	var errs []string
	s.check(node, v, "", &errs, depth)
	return len(errs) == 0
}

const maxDepth = 200

func (s *Schema) check(node, v any, path string, errs *[]string, depth int) {
	if depth > maxDepth {
		*errs = append(*errs, path+": schema recursion too deep")
		return
	}
	fail := func(format string, args ...any) {
		*errs = append(*errs, path+": "+fmt.Sprintf(format, args...))
	}
	switch b := node.(type) {
	case bool:
		if !b {
			fail("not allowed")
		}
		return
	case map[string]any:
	default:
		return
	}
	sch := node.(map[string]any)

	if ref, ok := sch["$ref"].(string); ok {
		target, err := s.resolve(ref)
		if err != nil {
			fail("%v", err)
		} else {
			s.check(target, v, path, errs, depth+1)
		}
	}
	if t, ok := sch["type"]; ok && !typeMatches(t, v) {
		fail("want type %v, got %s", t, typeName(v))
		return
	}
	if c, ok := sch["const"]; ok && !equal(c, v) {
		fail("want const %v, got %v", c, v)
	}
	if e, ok := sch["enum"].([]any); ok {
		found := false
		for _, x := range e {
			if equal(x, v) {
				found = true
				break
			}
		}
		if !found {
			fail("value %v not in enum %v", v, e)
		}
	}
	if all, ok := sch["allOf"].([]any); ok {
		for _, sub := range all {
			s.check(sub, v, path, errs, depth+1)
		}
	}
	if anyOf, ok := sch["anyOf"].([]any); ok {
		matched := false
		for _, sub := range anyOf {
			if s.valid(sub, v, depth+1) {
				matched = true
				break
			}
		}
		if !matched {
			fail("matches none of anyOf (%d branches)", len(anyOf))
		}
	}
	if oneOf, ok := sch["oneOf"].([]any); ok {
		n := 0
		for _, sub := range oneOf {
			if s.valid(sub, v, depth+1) {
				n++
			}
		}
		if n != 1 {
			fail("matches %d of oneOf, want exactly 1", n)
		}
	}
	if not, ok := sch["not"]; ok && s.valid(not, v, depth+1) {
		fail("matches a schema under not")
	}
	if cond, ok := sch["if"]; ok {
		if s.valid(cond, v, depth+1) {
			if then, ok := sch["then"]; ok {
				s.check(then, v, path, errs, depth+1)
			}
		} else if els, ok := sch["else"]; ok {
			s.check(els, v, path, errs, depth+1)
		}
	}

	switch t := v.(type) {
	case map[string]any:
		props, _ := sch["properties"].(map[string]any)
		if req, ok := sch["required"].([]any); ok {
			for _, r := range req {
				if _, has := t[r.(string)]; !has {
					fail("missing required %q", r)
				}
			}
		}
		keys := make([]string, 0, len(t))
		for k := range t {
			keys = append(keys, k)
		}
		sort.Strings(keys)
		for _, k := range keys {
			if ps, ok := props[k]; ok {
				s.check(ps, t[k], path+"."+k, errs, depth+1)
				continue
			}
			if ap, ok := sch["additionalProperties"]; ok {
				s.check(ap, t[k], path+"."+k, errs, depth+1)
			}
		}
		if pn, ok := sch["propertyNames"]; ok {
			for _, k := range keys {
				s.check(pn, k, path+"[key "+k+"]", errs, depth+1)
			}
		}
	case []any:
		if items, ok := sch["items"]; ok {
			for i, x := range t {
				s.check(items, x, fmt.Sprintf("%s[%d]", path, i), errs, depth+1)
			}
		}
		if n, ok := num(sch["minItems"]); ok && float64(len(t)) < n {
			fail("want at least %v items", n)
		}
	case string:
		if n, ok := num(sch["minLength"]); ok && float64(len([]rune(t))) < n {
			fail("shorter than %v", n)
		}
		if n, ok := num(sch["maxLength"]); ok && float64(len([]rune(t))) > n {
			fail("longer than %v", n)
		}
		if p, ok := sch["pattern"].(string); ok {
			if re, err := regexp.Compile(p); err == nil && !re.MatchString(t) {
				fail("does not match pattern %q", p)
			}
		}
	case json.Number:
		f, _ := t.Float64()
		if n, ok := num(sch["minimum"]); ok && f < n {
			fail("below minimum %v", n)
		}
		if n, ok := num(sch["maximum"]); ok && f > n {
			fail("above maximum %v", n)
		}
	}
}

func num(v any) (float64, bool) {
	n, ok := v.(json.Number)
	if !ok {
		return 0, false
	}
	f, err := n.Float64()
	return f, err == nil
}

func typeMatches(t, v any) bool {
	switch tt := t.(type) {
	case string:
		return isType(tt, v)
	case []any:
		for _, x := range tt {
			if s, ok := x.(string); ok && isType(s, v) {
				return true
			}
		}
	}
	return false
}

func isType(t string, v any) bool {
	switch t {
	case "null":
		return v == nil
	case "boolean":
		_, ok := v.(bool)
		return ok
	case "string":
		_, ok := v.(string)
		return ok
	case "object":
		_, ok := v.(map[string]any)
		return ok
	case "array":
		_, ok := v.([]any)
		return ok
	case "number":
		_, ok := v.(json.Number)
		return ok
	case "integer":
		n, ok := v.(json.Number)
		if !ok {
			return false
		}
		f, err := n.Float64()
		return err == nil && f == math.Trunc(f)
	}
	return false
}

func typeName(v any) string {
	switch t := v.(type) {
	case nil:
		return "null"
	case bool:
		return "boolean"
	case string:
		return "string"
	case map[string]any:
		return "object"
	case []any:
		return "array"
	case json.Number:
		return "number " + t.String()
	}
	return fmt.Sprintf("%T", v)
}

func equal(a, b any) bool {
	if an, ok := a.(json.Number); ok {
		bn, ok := b.(json.Number)
		if !ok {
			return false
		}
		af, _ := an.Float64()
		bf, _ := bn.Float64()
		return af == bf
	}
	return reflect.DeepEqual(a, b)
}
