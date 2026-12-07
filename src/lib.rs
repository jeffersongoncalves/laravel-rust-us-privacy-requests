//! US state privacy consumer requests for Laravel for Rust: open a request with the consumer's
//! state, whose law (laravel-rust-us-privacy) sets the deadline, its one extension and the appeal
//! window; authenticate the requester, fulfil access and portability (a JSON export on a disk) or
//! deletion (the privacy engine's anonymization) on its own, answer the others by hand, handle
//! appeals of refusals and list overdue requests and appeals (`us-privacy:requests-overdue`).
//! Opt-outs need no authentication: see laravel-rust-us-privacy-opt-out.

use laravel::config::{Config, Env};
use laravel::console::clap;
use laravel::container::Registrar;
use laravel::db::{self, col};
use laravel::foundation::ServiceProvider;
use laravel::model::{create, model, update};
use laravel::time::{Span, Timestamp, ToSpan, tz::TimeZone};
use laravel_rust_privacy::{Key, Record, Subject};
use laravel_rust_us_privacy::StateRules;
use serde_json::{Map, Value};

/// Consumer rights handled as authenticated requests under the state laws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestType {
    /// Confirm processing and access the data.
    Access,
    /// Not in Utah and Iowa.
    Correct,
    Delete,
    /// A portable, readily usable copy.
    Portability,
    /// The list of specific third parties (Oregon, Delaware, Minnesota, Maryland).
    ThirdParties,
    /// Question the result of profiling (Minnesota).
    Profiling,
}

impl RequestType {
    pub const ALL: [Self; 6] = [
        Self::Access,
        Self::Correct,
        Self::Delete,
        Self::Portability,
        Self::ThirdParties,
        Self::Profiling,
    ];

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Access => "access",
            Self::Correct => "correct",
            Self::Delete => "delete",
            Self::Portability => "portability",
            Self::ThirdParties => "third_parties",
            Self::Profiling => "profiling",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == value)
    }

    /// Types [`fulfil`] handles on its own; the others are answered by hand, then [`complete`].
    #[must_use]
    pub fn is_automatic(self) -> bool {
        matches!(self, Self::Access | Self::Delete | Self::Portability)
    }

    /// The right in the state rules (`StateRules::rights`).
    #[must_use]
    pub fn right(self) -> &'static str {
        match self {
            Self::ThirdParties => "list_third_parties",
            Self::Profiling => "question_profiling",
            other => other.as_str(),
        }
    }
}

/// `pending`, `appealed`, `completed` or `rejected`.
pub const PENDING: &str = "pending";
/// The consumer appealed the refusal and waits for the decision.
pub const APPEALED: &str = "appealed";
pub const COMPLETED: &str = "completed";
pub const REJECTED: &str = "rejected";

#[model(table = "us_privacy_consumer_requests")]
pub struct ConsumerRequest {
    pub id: i64,
    pub subject_type: Option<String>,
    pub subject_id: Option<String>,
    pub requester_name: Option<String>,
    pub requester_email: Option<String>,
    /// A [`RequestType`] as text.
    pub r#type: String,
    /// [`PENDING`], [`APPEALED`], [`COMPLETED`] or [`REJECTED`].
    pub status: String,
    /// The consumer's two-letter state: its law sets the deadlines and the appeal (`None` =
    /// unknown, the fallback rules).
    pub state: Option<String>,
    pub details: Option<String>,
    pub response: Option<String>,
    pub export_path: Option<String>,
    pub due_at: Timestamp,
    pub extended_at: Option<Timestamp>,
    pub extension_reason: Option<String>,
    pub verified_at: Option<Timestamp>,
    pub completed_at: Option<Timestamp>,
    pub appealed_at: Option<Timestamp>,
    pub appeal_reason: Option<String>,
    pub appeal_due_at: Option<Timestamp>,
    pub appeal_extended_at: Option<Timestamp>,
    /// `granted` or `denied`.
    pub appeal_result: Option<String>,
    pub appeal_response: Option<String>,
    pub appeal_decided_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl ConsumerRequest {
    #[must_use]
    pub fn kind(&self) -> Option<RequestType> {
        RequestType::parse(&self.r#type)
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        self.status == PENDING || self.status == APPEALED
    }

    #[must_use]
    pub fn is_verified(&self) -> bool {
        self.verified_at.is_some()
    }

    #[must_use]
    pub fn is_overdue(&self) -> bool {
        self.status == PENDING && self.due_at < Timestamp::now()
    }

    #[must_use]
    pub fn is_appeal_overdue(&self) -> bool {
        self.status == APPEALED && self.appeal_due_at.is_some_and(|at| at < Timestamp::now())
    }

    /// The law of the consumer's state, or the `unknown_state` fallback when it is unknown.
    #[must_use]
    pub fn rules(&self) -> Option<StateRules> {
        laravel_rust_us_privacy::rules_for(self.state.as_deref(), laravel::time::today())
    }

    /// Whether the consumer's state law grants this right (you may still honor it voluntarily).
    #[must_use]
    pub fn is_right_granted(&self) -> bool {
        match (self.rules(), self.kind()) {
            (Some(rules), Some(kind)) => rules.has_right(kind.right()),
            _ => false,
        }
    }

    #[must_use]
    pub fn subject(&self) -> Option<Subject> {
        Some(Subject::new(
            self.subject_type.clone()?,
            self.subject_id.clone()?,
        ))
    }
}

/// Who asks, when not (yet) a known user.
#[derive(Debug, Clone, Default)]
pub struct Requester {
    pub name: Option<String>,
    pub email: Option<String>,
    pub details: Option<String>,
}

/// Package config, from `US_PRIVACY_REQUESTS_*`.
#[derive(Debug, Clone)]
pub struct RequestsConfig {
    /// `US_PRIVACY_REQUESTS_FALLBACK_DEADLINE`, default `45 days`: only for a state without a
    /// law in force. The others follow their state law.
    pub fallback_deadline: Span,
    /// `US_PRIVACY_REQUESTS_DISK` (the default disk when unset) and
    /// `US_PRIVACY_REQUESTS_DIRECTORY` (`us-privacy/requests`). Keep it private: the file holds
    /// the consumer's personal data.
    pub disk: Option<String>,
    pub directory: String,
    /// Other models holding a consumer's data: (privacy model name, column holding the subject id).
    pub related: Vec<(String, String)>,
}

fn config() -> RequestsConfig {
    laravel::config::config()
        .section::<RequestsConfig>()
        .clone()
}

fn closed(request: &ConsumerRequest) -> laravel::Result<()> {
    if request.is_open() {
        return Ok(());
    }
    Err(laravel::Error::msg(format!(
        "Request [{}] is already closed.",
        request.id
    )))
}

fn add_span(at: Timestamp, span: Span) -> laravel::Result<Timestamp> {
    Ok(at
        .to_zoned_datetime(TimeZone::UTC)
        .checked_add(span)?
        .timestamp())
}

/// Open a request. The deadline follows the law of the consumer's `state` (a two-letter code;
/// `None` = unknown: the `unknown_state` fallback, by default the strictest rules).
///
/// # Errors
///
/// When the insert fails.
pub async fn open(
    kind: RequestType,
    subject: Option<&Subject>,
    requester: Requester,
    state: Option<&str>,
) -> laravel::Result<ConsumerRequest> {
    let state = state.map(str::to_ascii_uppercase);
    let now = Timestamp::now();
    let due_at = match laravel_rust_us_privacy::rules_for(state.as_deref(), laravel::time::today())
    {
        Some(rules) => rules.request_deadline(now, false)?,
        None => add_span(now, config().fallback_deadline)?,
    };
    create!(ConsumerRequest {
        subject_type: subject.map(|s| s.kind.clone()),
        subject_id: subject.map(|s| s.id.clone()),
        requester_name: requester.name,
        requester_email: requester.email,
        r#type: kind.as_str(),
        status: PENDING,
        state,
        details: requester.details,
        response: None::<String>,
        export_path: None::<String>,
        due_at,
        extended_at: None::<Timestamp>,
        extension_reason: None::<String>,
        verified_at: None::<Timestamp>,
        completed_at: None::<Timestamp>,
        appealed_at: None::<Timestamp>,
        appeal_reason: None::<String>,
        appeal_due_at: None::<Timestamp>,
        appeal_extended_at: None::<Timestamp>,
        appeal_result: None::<String>,
        appeal_response: None::<String>,
        appeal_decided_at: None::<Timestamp>,
    })
    .await
}

/// Mark the requester's identity as authenticated, attaching the subject when given. Required
/// before [`fulfil`]: never export or erase on an unauthenticated request.
///
/// # Errors
///
/// When the update fails.
pub async fn verify(
    request: &mut ConsumerRequest,
    subject: Option<&Subject>,
) -> laravel::Result<()> {
    let (kind, id) = match subject {
        Some(s) => (Some(s.kind.clone()), Some(s.id.clone())),
        None => (request.subject_type.clone(), request.subject_id.clone()),
    };
    update!(request {
        verified_at: Some(Timestamp::now()),
        subject_type: kind,
        subject_id: id,
    })
    .await
}

/// Push the deadline back once by the state's extension (45 days) when reasonably necessary.
/// Tell the consumer, with `reason`, within the initial period.
///
/// # Errors
///
/// When the request is closed, already extended or past its deadline; or the update fails.
pub async fn extend(request: &mut ConsumerRequest, reason: &str) -> laravel::Result<()> {
    if request.status != PENDING || request.extended_at.is_some() {
        return Err(laravel::Error::msg(format!(
            "Request [{}] is closed or was already extended.",
            request.id
        )));
    }
    if request.due_at < Timestamp::now() {
        return Err(laravel::Error::msg(format!(
            "Request [{}] is past its deadline: extend it within the initial period.",
            request.id
        )));
    }
    let days = request.rules().map_or(45, |rules| rules.extension_days);
    let due_at = add_span(request.due_at, days.days())?;
    update!(request {
        due_at: due_at,
        extended_at: Some(Timestamp::now()),
        extension_reason: Some(reason.to_owned()),
    })
    .await
}

/// Handle an automatic request (access, portability: export to a file; delete: anonymize),
/// then complete it.
///
/// # Errors
///
/// When the request is closed, unverified, answered by hand, or has no subject; or when the
/// export or erasure fails.
pub async fn fulfil(request: &mut ConsumerRequest, response: Option<&str>) -> laravel::Result<()> {
    closed(request)?;
    if !request.is_verified() {
        return Err(laravel::Error::msg(format!(
            "Verify the requester's identity before fulfilling request [{}].",
            request.id
        )));
    }
    let kind = request
        .kind()
        .filter(|kind| kind.is_automatic())
        .ok_or_else(|| {
            laravel::Error::msg(format!(
                "Requests of type [{}] are answered by hand: call complete() when done.",
                request.r#type
            ))
        })?;
    let subject = request.subject().ok_or_else(|| {
        laravel::Error::msg(format!(
            "Request [{}] has no consumer: pass one to verify().",
            request.id
        ))
    })?;
    if kind == RequestType::Delete {
        erase(&subject).await?;
    } else {
        let path = export_to_file(&subject, &format!("request-{}.json", request.id)).await?;
        update!(request {
            export_path: Some(path)
        })
        .await?;
    }
    close(request, COMPLETED, response).await
}

/// Close a request answered by hand.
///
/// # Errors
///
/// When the request is closed or the update fails.
pub async fn complete(
    request: &mut ConsumerRequest,
    response: Option<&str>,
) -> laravel::Result<()> {
    closed(request)?;
    close(request, COMPLETED, response).await
}

/// Refuse a request. Tell the consumer why and, where their state has one, how to appeal.
///
/// # Errors
///
/// When the request is closed or the update fails.
pub async fn reject(request: &mut ConsumerRequest, reason: &str) -> laravel::Result<()> {
    closed(request)?;
    close(request, REJECTED, Some(reason)).await
}

async fn close(
    request: &mut ConsumerRequest,
    status: &str,
    response: Option<&str>,
) -> laravel::Result<()> {
    update!(request {
        status: status,
        response: response.map(str::to_owned),
        completed_at: Some(Timestamp::now()),
    })
    .await
}

/// The consumer appeals a refusal (or a partial answer). Every state but Utah requires an appeal
/// process; the decision is due within the state's window (45 or 60 days).
///
/// # Errors
///
/// When the request is not answered yet, was already appealed, or its state has no appeals; or
/// the update fails.
pub async fn appeal(request: &mut ConsumerRequest, reason: Option<&str>) -> laravel::Result<()> {
    if !(request.status == REJECTED || request.status == COMPLETED) || request.appealed_at.is_some()
    {
        return Err(laravel::Error::msg(format!(
            "Request [{}] is not answered yet or was already appealed.",
            request.id
        )));
    }
    let now = Timestamp::now();
    let Some(due) = request
        .rules()
        .map(|rules| rules.appeal_deadline(now, false))
        .transpose()?
        .flatten()
    else {
        return Err(laravel::Error::msg(format!(
            "The law of [{}] has no appeal process.",
            request.state.as_deref().unwrap_or("-")
        )));
    };
    update!(request {
        status: APPEALED.to_owned(),
        appealed_at: Some(now),
        appeal_reason: reason.map(str::to_owned),
        appeal_due_at: Some(due),
    })
    .await
}

/// Extend the appeal decision once where the state allows it (Colorado, Oregon, Minnesota).
///
/// # Errors
///
/// When there is no pending appeal, it was already extended, the state allows no extension or
/// it is past its deadline; or the update fails.
pub async fn extend_appeal(request: &mut ConsumerRequest, reason: &str) -> laravel::Result<()> {
    let days = request
        .rules()
        .map_or(0, |rules| rules.appeal_extension_days);
    let Some(due) = request.appeal_due_at else {
        return Err(laravel::Error::msg(format!(
            "Request [{}] has no pending appeal.",
            request.id
        )));
    };
    if request.status != APPEALED || request.appeal_extended_at.is_some() || days == 0 {
        return Err(laravel::Error::msg(format!(
            "The appeal of request [{}] cannot be extended.",
            request.id
        )));
    }
    if due < Timestamp::now() {
        return Err(laravel::Error::msg(format!(
            "The appeal of request [{}] is past its deadline.",
            request.id
        )));
    }
    let reasons = format!(
        "{}\nAppeal: {reason}",
        request.extension_reason.as_deref().unwrap_or_default()
    );
    update!(request {
        appeal_due_at: Some(add_span(due, days.days())?),
        appeal_extended_at: Some(Timestamp::now()),
        extension_reason: Some(reasons.trim().to_owned()),
    })
    .await
}

/// Decide the appeal in writing, with the reasons. Granted: the request is pending again, to be
/// answered by the appeal deadline. Denied: it closes; the response must tell the consumer how to
/// contact their attorney general to submit a complaint.
///
/// # Errors
///
/// When there is no pending appeal or the update fails.
pub async fn decide_appeal(
    request: &mut ConsumerRequest,
    granted: bool,
    response: &str,
) -> laravel::Result<()> {
    if request.status != APPEALED {
        return Err(laravel::Error::msg(format!(
            "Request [{}] has no pending appeal.",
            request.id
        )));
    }
    let now = Timestamp::now();
    let due_at = if granted {
        request.appeal_due_at.unwrap_or(now)
    } else {
        request.due_at
    };
    update!(request {
        appeal_result: Some(if granted { "granted" } else { "denied" }.to_owned()),
        appeal_response: Some(response.to_owned()),
        appeal_decided_at: Some(now),
        status: if granted { PENDING } else { REJECTED }.to_owned(),
        due_at: due_at,
        completed_at: (!granted).then_some(now),
    })
    .await
}

/// A key as the column most likely holds it: an integer when it parses as one.
fn key(id: &str) -> Key {
    id.parse::<i64>().map_or_else(|_| Key::from(id), Key::from)
}

/// Every record of the subject: `(privacy model name, key)`. The subject's own row when its
/// `kind` is a registered privacy model, plus the related models' rows pointing at it.
///
/// # Errors
///
/// When a query fails or a related model isn't registered.
pub async fn records(subject: &Subject) -> laravel::Result<Vec<(String, Key)>> {
    let privacy = laravel::config::config()
        .section::<laravel_rust_privacy::PrivacyConfig>()
        .clone();
    let mut found = Vec::new();
    if privacy.model(&subject.kind).is_ok() {
        found.push((subject.kind.clone(), key(&subject.id)));
    }
    for (name, column) in config().related {
        let spec = privacy.model(&name)?;
        let filter = match key(&subject.id) {
            Key::Int(id) => col(column.as_str()).eq(id),
            Key::Text(id) => col(column.as_str()).eq(id),
        };
        let rows: Vec<Record> = db::table(spec.table.as_str())
            .select([spec.key.as_str()])
            .filter(filter)
            .order_by(spec.key.as_str())
            .get()
            .await?;
        for row in rows {
            match row.0.get(&spec.key) {
                Some(Value::Number(n)) if n.is_i64() => {
                    found.push((name.clone(), Key::Int(n.as_i64().unwrap_or_default())))
                }
                Some(Value::String(text)) => found.push((name.clone(), Key::from(text.as_str()))),
                _ => {}
            }
        }
    }
    Ok(found)
}

/// The consumer's declared personal data (access and portability), grouped by privacy model: `{"User": [{..}], "Order": [..]}`.
///
/// # Errors
///
/// When a query fails.
pub async fn export(subject: &Subject) -> laravel::Result<Map<String, Value>> {
    let mut data = Map::new();
    for (model, id) in records(subject).await? {
        if let Some(row) = laravel_rust_privacy::export(&model, id).await? {
            let list = data
                .entry(model)
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Value::Array(list) = list {
                list.push(Value::Object(row));
            }
        }
    }
    Ok(data)
}

/// [`export`] as pretty JSON at `<directory>/<filename>` on the configured disk. Returns the path.
///
/// # Errors
///
/// When the export or the write fails.
pub async fn export_to_file(subject: &Subject, filename: &str) -> laravel::Result<String> {
    let config = config();
    let path = format!("{}/{filename}", config.directory.trim_matches('/'));
    let json = serde_json::to_vec_pretty(&export(subject).await?)
        .map_err(|error| laravel::Error::msg(error.to_string()))?;
    let disk = match &config.disk {
        Some(name) => laravel::storage::disk(name)?,
        None => laravel::storage::default_disk()?,
    };
    disk.put(&path, json).await?;
    Ok(path)
}

/// Anonymize every record of the subject (each field's strategy, `Keep` columns stay for the
/// exceptions to deletion; tombstoned and audited by the engine). Returns how many records.
///
/// # Errors
///
/// When a query fails.
pub async fn erase(subject: &Subject) -> laravel::Result<usize> {
    let records = records(subject).await?;
    for (model, id) in &records {
        laravel_rust_privacy::anonymize(model, id.clone()).await?;
    }
    Ok(records.len())
}

/// Open requests past their deadline, oldest first.
///
/// # Errors
///
/// When the query fails.
pub async fn overdue() -> laravel::Result<Vec<ConsumerRequest>> {
    ConsumerRequest::query()
        .filter(ConsumerRequest::status.eq(PENDING) & ConsumerRequest::due_at.lt(Timestamp::now()))
        .order_by(ConsumerRequest::due_at.asc())
        .get()
        .await
}

/// Appeals past their decision deadline, oldest first.
///
/// # Errors
///
/// When the query fails.
pub async fn appeal_overdue() -> laravel::Result<Vec<ConsumerRequest>> {
    ConsumerRequest::query()
        .filter(
            ConsumerRequest::status.eq(APPEALED) & db::col("appeal_due_at").lt(Timestamp::now()),
        )
        .order_by(ConsumerRequest::id.asc())
        .get()
        .await
}

/// `us-privacy:requests-overdue`: the requests and appeals past their deadline.
#[derive(clap::Parser)]
#[command(
    name = "us-privacy:requests-overdue",
    about = "List consumer requests and appeals past their legal deadline"
)]
pub struct OverdueCommand;

#[laravel::console::command]
impl OverdueCommand {
    async fn handle(self) -> laravel::Result<()> {
        let requests = overdue().await?;
        let appeals = appeal_overdue().await?;
        for request in &requests {
            println!("#{} {} due {}", request.id, request.r#type, request.due_at);
        }
        for request in &appeals {
            if let Some(due) = request.appeal_due_at {
                println!("#{} appeal due {due}", request.id);
            }
        }
        if requests.is_empty() && appeals.is_empty() {
            println!("No overdue consumer requests or appeals.");
        } else {
            println!(
                "{} overdue consumer request(s), {} overdue appeal(s).",
                requests.len(),
                appeals.len()
            );
        }
        Ok(())
    }
}

/// Registers the `us_privacy_consumer_requests` migration and `us-privacy:requests-overdue`.
#[derive(Debug, Clone, Default)]
pub struct UsPrivacyRequestsServiceProvider {
    related: Vec<(String, String)>,
}

impl UsPrivacyRequestsServiceProvider {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records of the privacy model `model` whose `column` holds the subject's id belong to the
    /// consumer too: `.related("Order", "user_id")`.
    #[must_use]
    pub fn related(mut self, model: impl Into<String>, column: impl Into<String>) -> Self {
        self.related.push((model.into(), column.into()));
        self
    }
}

impl ServiceProvider for UsPrivacyRequestsServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.set(RequestsConfig {
            fallback_deadline: env
                .get::<String>("US_PRIVACY_REQUESTS_FALLBACK_DEADLINE")
                .and_then(|text| text.parse::<Span>().ok())
                .unwrap_or_else(|| 45.days()),
            disk: env
                .get::<String>("US_PRIVACY_REQUESTS_DISK")
                .filter(|disk| !disk.is_empty()),
            directory: env
                .get("US_PRIVACY_REQUESTS_DIRECTORY")
                .unwrap_or_else(|| "us-privacy/requests".into()),
            related: self.related.clone(),
        });
    }

    fn register(&self, app: &mut Registrar) {
        app.migrations().add(migrations());
        app.commands().add::<OverdueCommand>();
    }
}

laravel::db::migrations!(fn migrations = "database/migrations");
