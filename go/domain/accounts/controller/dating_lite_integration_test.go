//go:build integration

package controller

import (
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"slices"
	"strings"
	"testing"

	"go.mongodb.org/mongo-driver/v2/bson"
	"go.mongodb.org/mongo-driver/v2/mongo"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	changes "github.com/fssrepository/myscoutee-base/server/go/common/config/mongo"
	auth "github.com/fssrepository/myscoutee-base/server/go/domain/accounts/controller"
	chat "github.com/fssrepository/myscoutee-base/server/go/domain/chat/controller"
	localization "github.com/fssrepository/myscoutee-base/server/go/domain/localization/service"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/dto"
	"github.com/fssrepository/myscoutee-server/go/domain/accounts/service"
	chatconfig "github.com/fssrepository/myscoutee-server/go/domain/chat/config"
	groups "github.com/fssrepository/myscoutee-server/go/domain/groups/service"
	"github.com/fssrepository/myscoutee-server/go/internal/testdb"
)

type liteApp struct {
	db   *mongo.Database
	mux  *http.ServeMux
	chat chat.ChatState
}

func newLiteApp(t *testing.T) liteApp {
	t.Helper()
	t.Setenv("FIREBASE_ENABLED", "false")
	t.Setenv("AUTH_MAX_ACTIVE_SESSIONS", "-1")
	db := testdb.Open(t)
	client := testdb.Redis(t)
	a, err := auth.NewAuth(t.Context(), bootstrap.Databases{Demo: db, Real: db, Redis: client, Changes: map[*mongo.Database]*changes.Changes{db: nil}}, map[*mongo.Database]*localization.Cache{db: localization.Consumer(nil)})
	if err != nil {
		t.Fatal(err)
	}
	a.Notifications.Workspaces = groups.NotificationWorkspaces
	mux := http.NewServeMux()
	a.Register(mux, service.Read)
	a.RegisterProfileWrites(mux, service.ProfileWriter{})
	Register(mux, a)
	return liteApp{db, mux, chat.ClientState(a, client, chatconfig.Presentation())}
}

func (app liteApp) request(t *testing.T, actor, method, path, body string, want int, out any) {
	t.Helper()
	r := httptest.NewRequestWithContext(t.Context(), method, path, strings.NewReader(body))
	r.Header.Set("X-App-Session-Kind", "demo")
	r.Header.Set("X-App-Session-Id", "session-"+actor)
	r.Header.Set("X-Demo-User-Id", actor)
	r.Header.Set("Content-Type", "application/json")
	w := httptest.NewRecorder()
	app.mux.ServeHTTP(w, r)
	if w.Code != want {
		t.Fatalf("%s %s by %q: status %d, want %d", method, path, actor, w.Code, want)
	}
	if out != nil {
		if err := json.Unmarshal(w.Body.Bytes(), out); err != nil {
			t.Fatalf("%s: %v", path, err)
		}
	}
}

func TestLiteSignInProfileAndDiscovery(t *testing.T) {
	app := newLiteApp(t)
	testdb.Insert(t, app.db, "users",
		bson.M{"userId": "actor", "name": "Member", "age": 32, "profileStatus": "public", "status": "A"},
		bson.M{"userId": "first", "name": "First", "age": 25, "profileStatus": "public", "status": "A"},
		bson.M{"userId": "second", "name": "Second", "age": 28, "profileStatus": "public", "status": "A"},
		bson.M{"userId": "older", "name": "Older", "age": 40, "profileStatus": "public", "status": "A"},
		bson.M{"userId": "private", "name": "Private", "age": 26, "profileStatus": "friends only", "status": "F"},
		bson.M{"userId": "operator", "name": "Operator", "age": 26, "profileStatus": "public", "status": "A", "operator": true},
		bson.M{"userId": "other", "name": "Other", "age": 27, "profileStatus": "public", "status": "A", "workspaceGroupId": "office"})
	const login = `{"attemptId":"demo-sign-in","provider":"demo"}`
	app.request(t, "", "POST", "/auth/session/login", login, 401, nil)
	app.request(t, "actor", "POST", "/auth/session/login", `{}`, 400, nil)
	for _, repeat := range []bool{false, true} {
		var response struct {
			Accepted, ExistingSession bool
			ActiveSessionCount        int
		}
		app.request(t, "actor", "POST", "/auth/session/login", login, 200, &response)
		if !response.Accepted || response.ExistingSession != repeat || response.ActiveSessionCount != 1 {
			t.Fatalf("unexpected demo login on repeat=%t: %+v", repeat, response)
		}
	}
	app.request(t, "first", "POST", "/auth/session/login", login, 409, nil)
	testdb.Count(t, app.db, "userNotifications", bson.M{"recipientUserId": "actor"}, 0)

	profile := func(mode, visibility string) {
		t.Helper()
		var got struct{ ID, Name, InterfaceMode, ProfileStatus string }
		app.request(t, "actor", "GET", "/auth/me", "", 200, &got)
		if got.ID != "actor" || got.Name != "Member" || got.InterfaceMode != mode || got.ProfileStatus != visibility {
			t.Fatalf("profile = %+v, want %s / %s", got, mode, visibility)
		}
	}
	profile("lite", "public")
	const path = "/auth/me/profile"
	app.request(t, "actor", "PATCH", path, `{"id":"actor","interfaceMode":"other"}`, 400, nil)
	app.request(t, "actor", "PATCH", path, `{"id":"first","interfaceMode":"advanced"}`, 403, nil)
	app.request(t, "actor", "PATCH", path, `{"id":"actor","interfaceMode":"advanced","name":"ignored","profileStatus":"inactive"}`, 200, nil)
	profile("advanced", "public")
	app.request(t, "actor", "PATCH", path, `{"id":"actor","interfaceMode":"lite"}`, 200, nil)
	profile("lite", "public")
	app.request(t, "actor", "POST", "/auth/me/filter-preferences", `{"userId":"first","filterPreferences":{"ageMin":25,"ageMax":28}}`, 200, nil)
	cards := func(body string) dto.UserGameCardsQueryResponse {
		t.Helper()
		var result dto.UserGameCardsQueryResponse
		app.request(t, "actor", "POST", "/game-cards/query", body, 200, &result)
		return result
	}
	page := cards(`{"mode":"single","pageSize":1}`)
	if page.FilterCount != 2 || len(page.CardUserIDs) != 1 || page.NextCursor == nil {
		t.Fatalf("first page: count=%d ids=%v", page.FilterCount, page.CardUserIDs)
	}
	next := cards(fmt.Sprintf(`{"pageSize":1,"cursor":%q,"excludedCardUserIds":[%q]}`, *page.NextCursor, page.CardUserIDs[0]))
	ids := slices.Concat(page.CardUserIDs, next.CardUserIDs)
	slices.Sort(ids)
	if !slices.Equal(ids, []string{"first", "second"}) || next.NextCursor != nil {
		t.Fatalf("unexpected pages: %v", ids)
	}
	for _, visibility := range []string{"friends only", "host only", "inactive", "public"} {
		app.request(t, "actor", "POST", path, fmt.Sprintf(`{"id":"actor","name":"Member","profileStatus":%q}`, visibility), 200, nil)
		profile("lite", visibility)
		want := 0
		if visibility == "public" {
			want = 2
		}
		if got := cards(`{}`); got.FilterCount != want || len(got.CardUserIDs) != want {
			t.Fatalf("%s: count=%d ids=%v", visibility, got.FilterCount, got.CardUserIDs)
		}
	}
	app.request(t, "actor", "POST", "/auth/me/logout", `{}`, 200, nil)
	app.request(t, "actor", "GET", "/auth/me", "", 401, nil)
}

func TestLiteContactConsentAndCounters(t *testing.T) {
	app := newLiteApp(t)
	testdb.Insert(t, app.db, "users", bson.M{"userId": "a", "name": "Alice", "profileStatus": "friends only", "status": "F"}, bson.M{"userId": "b", "name": "Bea", "profileStatus": "public", "status": "A"}, bson.M{"userId": "other", "name": "Other", "profileStatus": "public", "workspaceGroupId": "office"})
	const path = "/navigator/contacts/"
	const request = `{"action":"request"}`
	app.request(t, "a", "PUT", path+"other/chat-access", request, 404, nil)
	app.request(t, "a", "PUT", path+"b/chat-access", request, 403, nil)
	app.request(t, "a", "PUT", "/navigator/contacts", `{"contacts":[{"id":"b","userId":"b","name":"Bea","methods":[{"value":"private","type":"email"}]}]}`, 200, nil)
	for range 2 {
		app.request(t, "a", "PUT", path+"b/chat-access", request, 200, nil)
	}
	var pending dto.ContactChatAccessSnapshot
	app.request(t, "b", "GET", path+"chat-access", "", 200, &pending)
	if pending.PendingCount != 1 || len(pending.Records) != 1 || pending.Records[0].Version == nil || pending.Records[0].Status != "pending" || pending.Records[0].RequestedBy != "a" {
		t.Fatalf("expected one incoming request, got %+v", pending)
	}
	if len(pending.Records[0].Contact.Methods) != 0 {
		t.Fatal("request exposed private contact details")
	}
	testdb.Count(t, app.db, "userNotifications", bson.M{"recipientUserId": "b", "kind": "contact-chat-requested"}, 1)
	chats := app.chat.Chats(app.db, true, false, bson.M{"userId": "a"})
	if _, code := chats.Contact(t.Context(), "b"); code != 403 {
		t.Fatalf("chat before approval: %d", code)
	}
	approve := func(v int64) string { return fmt.Sprintf(`{"action":"approve","version":%d}`, v) }
	version := *pending.Records[0].Version
	app.request(t, "a", "PUT", path+"b/chat-access", approve(version), 403, nil)
	app.request(t, "b", "PUT", path+"a/chat-access", approve(version+1), 409, nil)
	testdb.Count(t, app.db, "users", bson.M{"userId": "b", "contactRequestsPending": 1}, 1)
	for range 2 {
		app.request(t, "b", "PUT", path+"a/chat-access", approve(version), 200, nil)
	}
	var approved dto.ContactChatAccessSnapshot
	app.request(t, "b", "GET", path+"chat-access", "", 200, &approved)
	if approved.PendingCount != 0 || len(approved.Records) != 1 || approved.Records[0].Status != "approved" || len(approved.Contacts) != 1 || approved.Contacts[0].UserID != "a" || len(approved.Contacts[0].Methods) != 0 {
		t.Fatalf("unexpected approval: %+v", approved)
	}
	testdb.Count(t, app.db, "userNotifications", bson.M{"recipientUserId": "a", "kind": "contact-chat-approved"}, 1)
	for range 2 {
		if _, code := chats.Contact(t.Context(), "b"); code != 200 {
			t.Fatalf("chat after approval: %d", code)
		}
	}
	testdb.Count(t, app.db, "chats", bson.M{"channelType": "contact", "memberIds": bson.A{"a", "b"}}, 2)
}
