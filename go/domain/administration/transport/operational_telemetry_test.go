package transport

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/fssrepository/myscoutee-base/server/go/common/bootstrap"
	support "github.com/fssrepository/myscoutee-base/server/go/common/transport"
	admin "github.com/fssrepository/myscoutee-server/go/domain/administration/service"
)

func TestProjectionOnlyAcknowledgesHandledSignals(t *testing.T) {
	token := strings.Repeat("x", 43)
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		var cmd signalCommand
		if r.Method != "POST" || r.URL.Path != signalPath || r.Header.Get("Authorization") != "Bearer "+token || r.Header.Get(support.ModeHeader) != "DEMO" || json.NewDecoder(r.Body).Decode(&cmd) != nil || cmd.Signal.Revisions["DERIVED"] != 42 {
			w.WriteHeader(400)
			return
		}
		w.Header().Set("Content-Type", "application/json")
		json.NewEncoder(w).Encode(receipt{Handled: cmd.Signal.Producer == "events"})
	}))
	defer server.Close()
	client, err := support.NewClient(server.URL, token, true, time.Second, time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	for _, producer := range []string{"events", "affinity", "unknown"} {
		err := SendSignal(t.Context(), client.For(true), admin.ProjectionSignal{Producer: producer, Revisions: map[string]int64{"DERIVED": 42}})
		if (err == nil) != (producer == "events") {
			t.Fatalf("%s: %v", producer, err)
		}
	}
}

func TestProjectionRejectsInvalidInputBeforeWriting(t *testing.T) {
	token := strings.Repeat("x", 43)
	t.Setenv("MYSCOUTEE_REMOTE_OPERATIONAL_TELEMETRY_COMMAND_TOKEN", token)
	mux := http.NewServeMux()
	if err := RegisterSignals(mux, bootstrap.Databases{}); err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct {
		token, body string
		status      int
	}{{"invalid", "{}", 401}, {token, `{"signal":{"producer":"events","revisions":{"DERIVED":0}}}`, 400}, {token, `{"signal":{"producer":"notifications","revisions":{"OTHER":2}}}`, 400}} {
		r := httptest.NewRequest("POST", signalPath, strings.NewReader(tc.body))
		r.Header.Set(support.ModeHeader, "REAL")
		r.Header.Set("Authorization", "Bearer "+tc.token)
		r.Header.Set("Content-Type", "application/json")
		w := httptest.NewRecorder()
		mux.ServeHTTP(w, r)
		if w.Code != tc.status {
			t.Fatalf("got %d want %d", w.Code, tc.status)
		}
	}
}
