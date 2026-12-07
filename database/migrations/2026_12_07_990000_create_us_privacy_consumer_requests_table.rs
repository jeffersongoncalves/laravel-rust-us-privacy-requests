use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("us_privacy_consumer_requests", |table| {
            table.id();
            // String keys: subjects may use int, UUID or ULID keys. Null until the requester is identified.
            table.string("subject_type").nullable();
            table.string("subject_id").nullable();
            table.string("requester_name").nullable();
            table.string("requester_email").nullable();
            table.string("type").length(30);
            table.string("status").length(20).index();
            // The consumer's state: its law sets the deadlines and the appeal.
            table.string("state").length(2).nullable();
            table.text("details").nullable();
            table.text("response").nullable();
            table.string("export_path").nullable();
            table.timestamp("due_at").index();
            table.timestamp("extended_at").nullable();
            table.text("extension_reason").nullable();
            table.timestamp("verified_at").nullable();
            table.timestamp("completed_at").nullable();
            table.timestamp("appealed_at").nullable();
            table.text("appeal_reason").nullable();
            table.timestamp("appeal_due_at").nullable().index();
            table.timestamp("appeal_extended_at").nullable();
            table.string("appeal_result").length(10).nullable();
            table.text("appeal_response").nullable();
            table.timestamp("appeal_decided_at").nullable();
            table.timestamp("created_at");
            table.timestamp("updated_at");

            table.index(["subject_type", "subject_id"]);
        })
        .await
}
