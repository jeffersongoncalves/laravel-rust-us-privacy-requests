use laravel::config::Env;
use laravel::db::{self, values};
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use laravel_rust_privacy::Subject;
use laravel_rust_us_privacy::{Field, ModelSpec, Strategy, UsPrivacyServiceProvider};
use laravel_rust_us_privacy_requests::{
    ConsumerRequest, RequestType, Requester, UsPrivacyRequestsServiceProvider, appeal,
    appeal_overdue, complete, decide_appeal, export, extend, extend_appeal, fulfil, open, overdue,
    reject, verify,
};

fn app() -> Application {
    Application::configure()
        .replace_env(Env::from_iter([
            ("APP_ENV", "testing"),
            (
                "APP_KEY",
                "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            ),
            ("SESSION_DRIVER", "memory"),
            ("DB_CONNECTION", "primary"),
            ("DATABASE_URL", "sqlite::memory:"),
            ("US_PRIVACY_REQUESTS_FALLBACK_DEADLINE", "0 days"),
        ]))
        .with_providers(|providers| {
            providers.add(
                UsPrivacyServiceProvider::new()
                    .model(
                        ModelSpec::new("User", "users")
                            .field(Field::new("email").anonymize(Strategy::Mask)),
                    )
                    .model(ModelSpec::new("Order", "orders").field(Field::new("address"))),
            );
            providers.add(UsPrivacyRequestsServiceProvider::new().related("Order", "user_id"));
        })
        .refresh_database()
        .create()
}

fn days(request: &ConsumerRequest, until: Timestamp) -> i64 {
    until
        .duration_since(request.created_at)
        .as_secs()
        .saturating_add(43_200)
        / 86_400
}

async fn seed() -> laravel::Result<()> {
    let connection = db::default_connection()?;
    connection
        .schema()
        .create("users", |table| {
            table.id();
            table.string("email").nullable();
            table.timestamps();
        })
        .await?;
    connection
        .schema()
        .create("orders", |table| {
            table.id();
            table.big_integer("user_id");
            table.string("address").nullable();
            table.timestamps();
        })
        .await?;
    db::table("users")
        .insert(values! { email: "ana@example.com" })
        .await?;
    db::table("orders")
        .insert(values! { user_id: 1_i64, address: "1 Main St" })
        .await?;
    Ok(())
}

#[tokio::test]
async fn access_exports_and_delete_erases() {
    app()
        .scope(async || {
            seed().await?;
            laravel::storage::fake("local")?;
            let ana = Subject::new("User", 1);

            let mut access =
                open(RequestType::Access, None, Requester::default(), Some("va")).await?;
            assert_eq!(access.state.as_deref(), Some("VA"));
            assert!(access.is_right_granted());
            assert!(
                fulfil(&mut access, None).await.is_err(),
                "not authenticated yet"
            );
            verify(&mut access, Some(&ana)).await?;
            fulfil(&mut access, Some("Sent by email")).await?;
            assert_eq!(
                access.export_path.as_deref(),
                Some("us-privacy/requests/request-1.json")
            );

            let mut delete =
                open(RequestType::Delete, Some(&ana), Requester::default(), None).await?;
            verify(&mut delete, None).await?;
            fulfil(&mut delete, None).await?;
            let data = export(&ana).await?;
            assert_eq!(data["User"][0]["email"], "a**************");
            assert!(data["Order"][0]["address"].is_null());

            let third = open(
                RequestType::ThirdParties,
                None,
                Requester::default(),
                Some("VA"),
            )
            .await?;
            assert!(!third.is_right_granted(), "not a Virginia right");
            let third = open(
                RequestType::ThirdParties,
                None,
                Requester::default(),
                Some("OR"),
            )
            .await?;
            assert!(third.is_right_granted());
            Ok::<(), laravel::Error>(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn deadlines_follow_the_state_law() {
    app()
        .scope(async || {
            let mut va = open(RequestType::Correct, None, Requester::default(), Some("VA")).await?;
            assert_eq!(days(&va, va.due_at), 45);
            extend(&mut va, "Reasonably necessary").await?;
            assert_eq!(days(&va, va.due_at), 90);
            assert!(extend(&mut va, "Again").await.is_err(), "only once");

            let ia = open(RequestType::Access, None, Requester::default(), Some("IA")).await?;
            assert_eq!(days(&ia, ia.due_at), 90);

            let unknown = open(RequestType::Access, None, Requester::default(), None).await?;
            assert_eq!(days(&unknown, unknown.due_at), 45, "strictest");

            let california =
                open(RequestType::Access, None, Requester::default(), Some("CA")).await?;
            assert_eq!(days(&california, california.due_at), 0, "fallback deadline");
            assert_eq!(overdue().await?.len(), 1);
            Ok::<(), laravel::Error>(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn appeals() {
    app()
        .scope(async || {
            let mut utah =
                open(RequestType::Delete, None, Requester::default(), Some("UT")).await?;
            assert!(appeal(&mut utah, None).await.is_err(), "not answered yet");
            reject(&mut utah, "Identity not verified").await?;
            assert!(
                appeal(&mut utah, None).await.is_err(),
                "Utah has no appeals"
            );

            let mut va = open(RequestType::Delete, None, Requester::default(), Some("VA")).await?;
            reject(&mut va, "Exempt").await?;
            appeal(&mut va, Some("I disagree")).await?;
            assert_eq!(va.status, "appealed");
            assert_eq!(days(&va, va.appeal_due_at.unwrap()), 60);
            assert!(
                extend_appeal(&mut va, "x").await.is_err(),
                "Virginia: no extension"
            );
            assert!(appeal(&mut va, None).await.is_err(), "already appealed");
            decide_appeal(
                &mut va,
                false,
                "Denied. Contact the Virginia attorney general.",
            )
            .await?;
            assert_eq!(va.status, "rejected");
            assert_eq!(va.appeal_result.as_deref(), Some("denied"));

            let mut co = open(RequestType::Access, None, Requester::default(), Some("CO")).await?;
            complete(&mut co, Some("Partial answer")).await?;
            appeal(&mut co, None).await?;
            assert_eq!(days(&co, co.appeal_due_at.unwrap()), 45);
            extend_appeal(&mut co, "Complex").await?;
            assert_eq!(days(&co, co.appeal_due_at.unwrap()), 105);
            assert!(appeal_overdue().await?.is_empty());
            decide_appeal(&mut co, true, "Granted").await?;
            assert_eq!(co.status, "pending");
            assert_eq!(co.due_at, co.appeal_due_at.unwrap());
            assert!(co.completed_at.is_none());
            Ok::<(), laravel::Error>(())
        })
        .await
        .unwrap();
}
