package dto

type Graph struct {
	GeneratedAtIso string      `json:"generatedAtIso" bson:"generatedAtIso"`
	Source         string      `json:"source" bson:"source"`
	LayoutVersion  string      `json:"layoutVersion" bson:"layoutVersion"`
	Nodes          []GraphNode `json:"nodes" bson:"nodes"`
	Edges          []GraphEdge `json:"edges" bson:"edges"`
}

type GraphMeta struct {
	GeneratedAtIso   string `json:"generatedAtIso" bson:"generatedAtIso"`
	Source           string `json:"source" bson:"source"`
	LayoutVersion    string `json:"layoutVersion" bson:"layoutVersion"`
	MemberCount      int    `json:"memberCount" bson:"memberCount"`
	LinkCount        int    `json:"linkCount" bson:"linkCount"`
	ComponentCount   int    `json:"componentCount" bson:"componentCount"`
	IsolatedCount    int    `json:"isolatedCount" bson:"isolatedCount"`
	MaxZoom          int    `json:"maxZoom" bson:"maxZoom"`
	TileSize         int    `json:"tileSize" bson:"tileSize"`
	NodeRenderBudget int    `json:"nodeRenderBudget" bson:"nodeRenderBudget"`
	EdgeRenderBudget int    `json:"edgeRenderBudget" bson:"edgeRenderBudget"`
	Materialized     bool   `json:"materialized" bson:"-"`
}

type GraphNeighborhood struct {
	GeneratedAtIso string      `json:"generatedAtIso" bson:"generatedAtIso"`
	Source         string      `json:"source" bson:"source"`
	LayoutVersion  string      `json:"layoutVersion" bson:"layoutVersion"`
	CenterUserID   string      `json:"centerUserId" bson:"centerUserId"`
	Depth          int         `json:"depth" bson:"depth"`
	Nodes          []GraphNode `json:"nodes" bson:"nodes"`
	Edges          []GraphEdge `json:"edges" bson:"edges"`
}

type GraphForests struct {
	GeneratedAtIso string        `json:"generatedAtIso" bson:"generatedAtIso"`
	Source         string        `json:"source" bson:"source"`
	LayoutVersion  string        `json:"layoutVersion" bson:"layoutVersion"`
	ForestCount    int           `json:"forestCount" bson:"forestCount"`
	ForestLevel    int           `json:"forestLevel" bson:"forestLevel"`
	MaxForestLevel int           `json:"maxForestLevel" bson:"maxForestLevel"`
	Limit          int           `json:"limit" bson:"limit"`
	Offset         int           `json:"offset" bson:"offset"`
	Forests        []GraphForest `json:"forests" bson:"forests"`
}

type GraphForest struct {
	ComponentID            string  `json:"componentId" bson:"componentId"`
	RepresentativeUserID   string  `json:"representativeUserId" bson:"representativeUserId"`
	RepresentativeName     string  `json:"representativeName" bson:"representativeName"`
	RepresentativeInitials string  `json:"representativeInitials" bson:"representativeInitials"`
	Gender                 string  `json:"gender" bson:"gender"`
	MemberCount            int     `json:"memberCount" bson:"memberCount"`
	EdgeCount              int     `json:"edgeCount" bson:"edgeCount"`
	WeightedDegree         float64 `json:"weightedDegree" bson:"weightedDegree"`
	X                      float64 `json:"x" bson:"x"`
	Y                      float64 `json:"y" bson:"y"`
	Z                      float64 `json:"z" bson:"z"`
	Radius                 float64 `json:"radius" bson:"radius"`
}

type GraphTile struct {
	GeneratedAtIso string      `json:"generatedAtIso" bson:"generatedAtIso"`
	Source         string      `json:"source" bson:"source"`
	LayoutVersion  string      `json:"layoutVersion" bson:"layoutVersion"`
	Z              int         `json:"z" bson:"z"`
	X              int         `json:"x" bson:"x"`
	Y              int         `json:"y" bson:"y"`
	NodeCount      int         `json:"nodeCount" bson:"nodeCount"`
	EdgeCount      int         `json:"edgeCount" bson:"edgeCount"`
	Truncated      bool        `json:"truncated" bson:"truncated"`
	Nodes          []GraphNode `json:"nodes" bson:"nodes"`
	Edges          []GraphEdge `json:"edges" bson:"edges"`
}

type GraphNode struct {
	ID             string   `json:"id" bson:"userId"`
	Name           string   `json:"name" bson:"name"`
	Initials       string   `json:"initials" bson:"initials"`
	Gender         string   `json:"gender" bson:"gender"`
	City           string   `json:"city" bson:"city"`
	Age            *int     `json:"age" bson:"age"`
	Headline       string   `json:"headline" bson:"headline"`
	TraitLabel     string   `json:"traitLabel" bson:"traitLabel"`
	StatusText     string   `json:"statusText" bson:"statusText"`
	ProfileStatus  string   `json:"profileStatus" bson:"profileStatus"`
	Image          *string  `json:"image" bson:"image"`
	Images         []string `json:"images" bson:"images"`
	ComponentID    *string  `json:"componentId" bson:"componentId"`
	X              *float64 `json:"x" bson:"x"`
	Y              *float64 `json:"y" bson:"y"`
	Z              *float64 `json:"z" bson:"z"`
	Degree         *int     `json:"degree" bson:"degree"`
	WeightedDegree *float64 `json:"weightedDegree" bson:"weightedDegree"`
	Centrality     *float64 `json:"centrality" bson:"centrality"`
}

type GraphEdge struct {
	ID            string  `json:"id" bson:"_id"`
	Source        string  `json:"source" bson:"sourceUserId"`
	Target        string  `json:"target" bson:"targetUserId"`
	Weight        float64 `json:"weight" bson:"weight"`
	AffinityScore float64 `json:"affinityScore" bson:"affinityScore"`
	UpdatedDate   string  `json:"updatedDate" bson:"updatedDate"`
}
