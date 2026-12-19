package service

import (
	"context"
	"maps"
	"net/http"
	"strings"

	"go.mongodb.org/mongo-driver/v2/bson"

	base "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/config"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/repository"
	"github.com/fssrepository/myscoutee-server/go/domain/groups/mapper"
)

func Select(ctx context.Context, a base.Accounts, p *base.Principal, r *http.Request) int {
	path := r.URL.Path
	if config.AccountPath(path) {
		return 0
	}
	account := p.User
	id := text(account, "activeWorkspaceGroupId")
	if path == "/auth/me/profile-ext" && r.Method == "GET" && r.URL.Query().Has("groupId") {
		id = r.URL.Query().Get("groupId")
	}
	if strings.TrimSpace(id) == "" {
		return 0
	}
	group, member, selected, status := repository.Workspace(ctx, a.DB, text(account, "userId"), id)
	if status != 0 {
		return status
	}
	p.User = selected
	if path == "/auth/me/profile-ext" {
		p.Workspace = mapper.Workspace(group, member, p.User)
	}
	return 0
}

func asUser(result bson.M) bson.M {
	user := maps.Clone(result)
	for _, key := range []string{"counterOverrides", "filterCount", "filterPreferences"} {
		delete(user, key)
	}
	return user
}

func extended(ctx context.Context, a base.Accounts, p *base.Principal, r *http.Request, result, account bson.M) error {
	entries, err := Experiences(ctx, a.DB, text(p.User, "userId"))
	if err != nil {
		return err
	}
	var parent bson.M
	if p.Workspace != nil {
		q := *p
		q.User = account
		q.Admin = false
		q.Operator = account["operator"] == true
		value := q.Profile("")
		if err = load(ctx, a, &q, value); err != nil {
			return err
		}
		parent = asUser(value)
	}
	out := bson.M{"profileExt": bson.M{"profile": asUser(result), "experienceEntries": entries, "affiliateCode": nil}, "workspace": p.Workspace, "accountProfile": parent}
	for _, key := range []string{"counterOverrides", "filterCount", "filterPreferences"} {
		out[key] = result[key]
	}
	if r.URL.Query().Has("groupId") {
		var id any
		if g := r.URL.Query().Get("groupId"); strings.TrimSpace(g) != "" {
			id = g
		}
		err = repository.Activate(ctx, a.DB, text(account, "userId"), id)
		if err != nil {
			return err
		}
	}
	clear(result)
	maps.Copy(result, out)
	return nil
}
