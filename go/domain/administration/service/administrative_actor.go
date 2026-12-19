package service

import (
	"context"
	"slices"
	"strings"
	"unicode"
	"unicode/utf8"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo/options"

	store "github.com/fssrepository/myscoutee-base/server/go/common/mongo"
	"github.com/fssrepository/myscoutee-base/server/go/common/util"
	accounts "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/service"
	"github.com/fssrepository/myscoutee-server/go/domain/administration/dto"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/api"
)

type Administrator struct {
	User  dto.AdminUser
	Group *string
}

func initials(email string) string {
	name, _, _ := strings.Cut(email, "@")
	var letters []rune
	for _, part := range strings.FieldsFunc(name, func(r rune) bool { return unicode.IsSpace(r) || strings.ContainsRune(".-_", r) }) {
		r, _ := utf8.DecodeRuneInString(part)
		letters = append(letters, unicode.ToUpper(r))
		if len(letters) == 2 {
			break
		}
	}
	return util.FirstNonBlank(string(letters), "AD")
}

func ResolveAdmin(ctx context.Context, a accounts.Accounts, p *accounts.Principal, requested string) (Administrator, int) {
	requested = strings.TrimSpace(requested)
	var denied Administrator
	lookup := func(id string) (bson.M, error) {
		if id == "" {
			return nil, nil
		}
		row, err := store.One[bson.M](a.DB.Collection("users").FindOne(ctx, bson.M{"userId": id}, options.FindOne().SetProjection(bson.M{"accountUserId": 1, "workspaceGroupId": 1, "hostTier": 1, "name": 1, "initials": 1, "headline": 1, "about": 1, "images": 1})))
		if err != nil || row == nil {
			return nil, err
		}
		return *row, nil
	}
	text := func(u bson.M, key string) string { v, _ := u[key].(string); return strings.TrimSpace(v) }
	var chosen bson.M
	var err error
	admin := dto.AdminUser{Headline: "Moderation workspace", About: "Reviews reports, feedback, and support chats.", Images: []string{}}
	if a.Config.FirebaseEnabled() {
		if !p.Admin || !a.Settings.IsAdminEmail(p.Email) {
			return denied, 403
		}
		admin.ID = strings.TrimSpace(p.Email)
		admin.Name, admin.Email, admin.Initials = admin.ID, admin.ID, initials(admin.ID)
	} else {
		if !a.Demo {
			return denied, 403
		}
		chosen, err = lookup(requested)
		if err != nil {
			return denied, 503
		}
		account := util.FirstNonBlank(text(chosen, "accountUserId"), requested)
		if account == "admin-demo-noel" {
			admin.ID, admin.Name, admin.Initials, admin.Email = account, "Noel Safety", "NS", "admin2@myscoutee.local"
		} else {
			admin.ID, admin.Name, admin.Initials, admin.Email = "admin-demo-ava", "Ava Moderation", "AM", "admin1@myscoutee.local"
		}
	}
	if requested != "" && requested != admin.ID && a.Config.FirebaseEnabled() {
		chosen, err = lookup(requested)
		if err != nil {
			return denied, 503
		}
	}
	current := chosen
	if requested != admin.ID || a.Config.FirebaseEnabled() {
		current, err = lookup(admin.ID)
		if err != nil {
			return denied, 503
		}
	}
	apply := func(u bson.M) {
		admin.Name = util.FirstNonBlank(text(u, "name"), admin.Name)
		admin.Initials = util.FirstNonBlank(text(u, "initials"), admin.Initials)
		admin.Headline = util.FirstNonBlank(text(u, "headline"), admin.Headline)
		admin.About = util.FirstNonBlank(text(u, "about"), admin.About)
		if u["images"] != nil {
			admin.Images = accounts.ProfileStrings(u["images"])
		}
	}
	apply(current)
	if requested != "" && requested != admin.ID {
		if text(chosen, "accountUserId") != admin.ID || !slices.Contains(groups.BaseIDs, text(chosen, "workspaceGroupId")) || !strings.EqualFold(text(chosen, "hostTier"), "Admin") {
			return denied, 403
		}
		current = chosen
		admin.ID = requested
		apply(current)
	}
	result := Administrator{User: admin}
	if group := text(current, "workspaceGroupId"); group != "" {
		result.Group = &group
	}
	return result, 200
}
