package transport

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"slices"
	"strings"
	"testing"
	"time"

	support "github.com/fssrepository/myscoutee-base/server/go/common/transport"
	jobs "github.com/fssrepository/myscoutee-base/server/go/domain/notifications/service"
	"go.mongodb.org/mongo-driver/v2/bson"
)

func TestRemovalQueuesRefundWithActorAndRequiresConfirmation(t *testing.T) {
	users := []string{"first", "second"}
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		var q paymentCommand
		if r.Method != "POST" || r.URL.Path != paymentRoot+"event-payment-cancellations/queue" || r.Header.Get(support.ModeHeader) != "DEMO" ||
			json.NewDecoder(r.Body).Decode(&q) != nil || !q.valid("queue") || *q.Scope.Active || q.Scope.GroupID != nil ||
			q.Source != "event" || !slices.Equal(q.Users, users) {
			w.WriteHeader(400)
			return
		}
		w.Header().Set("Content-Type", "application/json")
		json.NewEncoder(w).Encode(support.Receipt{Completed: q.Actor == "manager"})
	}))
	defer server.Close()
	client, err := support.NewClient(server.URL, strings.Repeat("x", 43), true, time.Second, time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	checkout := Checkout{requests: client}
	box := jobs.Outbox{Demo: true}
	if err := checkout.Queue(t.Context(), box, "event", users, "manager"); err != nil {
		t.Fatal(err)
	}
	if err := checkout.Queue(t.Context(), box, "event", users, "unconfirmed"); err == nil {
		t.Fatal("missing confirmation accepted")
	}
	if err := checkout.Acknowledge(t.Context(), box, bson.M{}); err == nil {
		t.Fatal("missing payment ID accepted")
	}
}

func TestQueueDoesNotPermitAnInactiveWorkerScope(t *testing.T) {
	active := false
	q := paymentCommand{Scope: support.JobScope{Active: &active}, Actor: "manager", Source: "event", Users: []string{"one"}}
	if !q.valid("queue") || q.valid("event-pending") {
		t.Fatal("interactive and worker scopes were mixed")
	}
	q.Users = []string{" "}
	if q.valid("queue") {
		t.Fatal("blank member accepted")
	}
	q.Users = make([]string, 4097)
	for i := range q.Users {
		q.Users[i] = "id"
	}
	if q.valid("queue") {
		t.Fatal("oversized member list accepted")
	}
}
