package service

import "testing"

func TestManagedRuntimeRequiresMatchingOwner(t *testing.T) {
	const root = "import:provider:42"
	const slot = root + ":slot:am"
	p := MemberReplacement{Kind: "group", ID: slot + ":stage:group:1", EventID: root, SubEventID: "stage"}
	if p.managedRuntime() != slot {
		t.Fatal("lost the recurring slot")
	}
	p.ID = groupOwner(slot, "stage", "stage:group:1")
	if p.managedRuntime() != slot {
		t.Fatal("generated group lost its slot")
	}
	p.EventID = root + ":slot:pm"
	if p.managedRuntime() != "" {
		t.Fatal("accepted another slot")
	}
	p.EventID = root
	p.SubEventID = "other"
	if p.managedRuntime() != "" {
		t.Fatal("accepted another stage")
	}
	p.Kind, p.ID, p.SubEventID = "subEvent", root+":unrelated:stage", "stage"
	if p.managedRuntime() != "" {
		t.Fatal("accepted a prefix instead of the full event ID")
	}
	p.Kind, p.ID = "asset", "asset-1"
	if p.managedRuntime() != "" {
		t.Fatal("unscoped asset inherited event management")
	}
}
