package controller

import (
	"encoding/json"
	"net/http"

	"go.mongodb.org/mongo-driver/v2/bson"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	account "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/service"
)

func experiences(w http.ResponseWriter, r *http.Request, a account.Accounts, p *account.Principal) {
	id, _ := p.User["userId"].(string)
	entries := bson.A{}
	var err error
	if r.Method == http.MethodPost {
		var input struct {
			Entries []map[string]string `json:"entries"`
		}
		if r.ContentLength != 0 && json.NewDecoder(r.Body).Decode(&input) != nil {
			w.WriteHeader(400)
			return
		}
		if id != "" {
			for _, item := range input.Entries {
				if item != nil {
					row := bson.M{}
					for k, v := range item {
						row[k] = v
					}
					entries = append(entries, row)
				}
			}
			entries, err = service.SaveExperiences(r.Context(), a.DB, p.User, entries)
		}
	} else if id != "" {
		entries, err = service.Experiences(r.Context(), a.DB, id)
	}
	if err != nil {
		w.WriteHeader(503)
		return
	}
	bootstrap.JSON(w, 200, bson.M{"userId": id, "entries": entries})
}
