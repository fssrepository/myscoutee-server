package service

import (
	"go.mongodb.org/mongo-driver/v2/bson"
	"testing"
)

func TestManagedMemberTransitions(t *testing.T) {
	m := ManagedMemberAction{Kind: "subEvent", Actor: "member", Target: "member", Action: "accept", Current: bson.M{"status": "pending", "pendingSource": "admin", "requestKind": "invite", "invitedByUserId": "peer"}, ApproveFirst: true}
	if p, _ := m.patch("now"); p["status"] != "pending" || p["requestKind"] != "approval" || p["invitedByUserId"] != "peer" {
		t.Fatal("peer invitation must wait for a manager")
	}
	m.ApproveFirst = false
	m.Current = bson.M{"status": "pending", "requestKind": "payment"}
	m.Manager = true
	if p, _ := m.patch("now"); p != nil {
		t.Fatal("payment bypassed")
	}
	m.Current = bson.M{"status": "accepted", "role": "Admin"}
	m.Stored = m.Current
	m.Action = "step-down-admin"
	if p, _ := m.patch("now"); p != nil {
		t.Fatal("last admin left")
	}
	m.Successor = true
	if p, _ := m.patch("now"); p["role"] != "Member" {
		t.Fatal("successor not recognized")
	}
	m.Kind = "asset"
	m.Action = "remove"
	m.Manager = false
	m.Current = bson.M{"status": "accepted", "role": "Member"}
	m.Stored = m.Current
	if p, _ := m.patch("now"); p != nil {
		t.Fatal("asset member removed own booking")
	}
	m.Kind = "group"
	if p, _ := m.patch("now"); p["status"] != "deleted" {
		t.Fatal("member cannot leave group")
	}
}
