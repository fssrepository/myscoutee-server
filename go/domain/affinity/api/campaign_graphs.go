package api

type Edge struct {
	Left, Right string
	Weight      float64
}

type GraphSnapshot struct {
	Users []string
	Edges []Edge
}
