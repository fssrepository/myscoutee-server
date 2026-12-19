package api

var BaseIDs = []string{"myscoutee-work", "myscoutee-community"}

func BaseID(kind string) string {
	switch kind {
	case "work":
		return BaseIDs[0]
	case "community":
		return BaseIDs[1]
	}
	return ""
}
