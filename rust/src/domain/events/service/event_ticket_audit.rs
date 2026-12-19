use super::{activities_members::text, event_ticket::CheckInResult};
use mongodb::{
    Database,
    bson::{Document, doc},
    error::Result,
};
use myscoutee_base::common::iso;
use time::OffsetDateTime;

impl CheckInResult {
    pub async fn record_replay(
        &self,
        db: &Database,
        actor: &str,
        at: OffsetDateTime,
    ) -> Result<()> {
        let now = iso(at);
        db.collection::<Document>("eventTicketAudit").insert_one(doc!{
 "action":"check-in-replay","result":"already_used","ticketId":self.ticket_id(),"eventId":self.event.get("sourceId"),"holderUserId":self.ticket.get("holderUserId"),
 "actorUserId":actor,"attemptedAtIso":&now,"originalUsedAtIso":text(&self.ticket,"usedAtIso"),"originalUsedByUserId":text(&self.ticket,"usedByUserId"),"createdDate":&now
 }).await?;
        Ok(())
    }
}
