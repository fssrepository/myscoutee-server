package com.raxim.myscoutee.domain.email.service;

import com.raxim.myscoutee.domain.email.api.EmailSendResult;

import com.raxim.myscoutee.domain.email.api.EmailSendRequest;

import static org.assertj.core.api.Assertions.assertThat;
import static org.mockito.ArgumentMatchers.any;
import static org.mockito.ArgumentMatchers.eq;
import static org.mockito.Mockito.verify;
import static org.mockito.Mockito.when;

import java.util.List;
import java.util.Map;

import org.junit.jupiter.api.Test;
import org.mockito.ArgumentCaptor;
import org.springframework.data.mongodb.core.MongoTemplate;
import org.springframework.data.mongodb.core.query.Query;

import com.raxim.myscoutee.domain.email.config.EmailProperties;
import com.raxim.myscoutee.domain.email.document.EmailOutboxItem;
import org.springframework.data.mongodb.core.query.Update;
import org.springframework.data.mongodb.core.FindAndModifyOptions;
import java.time.Instant;

@org.junit.jupiter.api.Tag("standard")
class PromotionalEmailDeliveryProcessorTest {
    @Test
    void interruptedDeliveryWakesUpEvenWhenNoOtherMailIsPending() {
        var mongo = org.mockito.Mockito.mock(MongoTemplate.class);
        var processor = new PromotionalEmailDeliveryProcessor(new EmailProperties(), mongo, null, null, null, null);
        var item = new EmailOutboxItem();
        Instant started = Instant.parse("2026-01-01T10:00:00Z");
        item.setUpdatedDate(started.toString());
        when(mongo.findOne(any(Query.class), eq(EmailOutboxItem.class))).thenReturn(item);
        assertThat(processor.recoverInterrupted(started)).isEqualTo(started.plusSeconds(120));
        processor.recoverInterrupted(started.plusSeconds(121));
        var update = ArgumentCaptor.forClass(Update.class);
        verify(mongo).updateMulti(any(Query.class), update.capture(), eq(EmailOutboxItem.class));
        assertThat(update.getValue().getUpdateObject().get("$set", org.bson.Document.class))
                .containsEntry("status", "UNKNOWN");
    }

    @Test
    void usesTheSnapshottedDeploymentNameAsSenderName() {
        EmailProperties properties = new EmailProperties();
        properties.setEnabled(true);
        properties.setFromEmail("no-reply@example.test");
        properties.setFromName("MyScoutee");
        MongoTemplate mongoTemplate =
                org.mockito.Mockito.mock(MongoTemplate.class);
        EmailProviderGateway gateway =
                org.mockito.Mockito.mock(EmailProviderGateway.class);
        EmailOutboxItem item = new EmailOutboxItem();
        item.setRecipientEmail("ada@example.test");
        item.setRecipientName("Ada");
        item.setSubject("A deployment message");
        item.setHtmlBody("<p>Hello</p>");
        item.setTextBody("Hello");
        item.setCategory("event");
        item.setRuleKey("event-rule");
        item.setTemplateKey("event-template");
        item.setUserId("user-1");
        item.setTemplateVariables(Map.of(
                "product_name",
                "Community Hub"));
        when(mongoTemplate.find(
                any(Query.class),
                eq(EmailOutboxItem.class)))
                .thenReturn(List.of(item, item));
        item.setId("outbox-1");
        when(mongoTemplate.findAndModify(any(Query.class), any(Update.class), any(FindAndModifyOptions.class), eq(EmailOutboxItem.class)))
                .thenReturn(item).thenReturn(null);
        when(gateway.send(any(EmailSendRequest.class)))
                .thenReturn(new EmailSendResult(
                        true,
                        "message-1",
                        null));
        when(gateway.currentProviderKey()).thenReturn("sendgrid");
        PromotionalEmailDeliveryProcessor processor =
                new PromotionalEmailDeliveryProcessor(
                        properties,
                        mongoTemplate,
                        gateway, null, null, null);

        int sent = processor.processPendingDeliveries();

        assertThat(sent).isEqualTo(1);
        ArgumentCaptor<EmailSendRequest> request =
                ArgumentCaptor.forClass(EmailSendRequest.class);
        verify(gateway).send(request.capture());
        assertThat(request.getValue().fromName())
                .isEqualTo("Community Hub");
    }
}
