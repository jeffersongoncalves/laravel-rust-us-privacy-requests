![Laravel Rust US Privacy Requests](banners/laravel-rust-us-privacy-requests.png)

# Laravel Rust US Privacy Requests

[![Release](https://img.shields.io/github/v/release/jeffersongoncalves/laravel-rust-us-privacy-requests?style=flat-square)](https://github.com/jeffersongoncalves/laravel-rust-us-privacy-requests/releases)
[![Tests](https://img.shields.io/github/actions/workflow/status/jeffersongoncalves/laravel-rust-us-privacy-requests/tests.yml?branch=main&label=tests&style=flat-square)](https://github.com/jeffersongoncalves/laravel-rust-us-privacy-requests/actions/workflows/tests.yml)
[![License](https://img.shields.io/github/license/jeffersongoncalves/laravel-rust-us-privacy-requests?style=flat-square)](LICENSE.md)

Consumer requests under the US state privacy laws for [Laravel for Rust](https://laravel.com/rust). Each request carries the consumer's state. That state's law, from [laravel-rust-us-privacy](https://github.com/jeffersongoncalves/laravel-rust-us-privacy), sets the deadline, its one extension and the appeal window. The crate:

- authenticates the requester;
- fulfils access and portability (a JSON export on a disk) and deletion (the privacy engine's anonymization) on its own;
- lets you answer the other request types by hand;
- handles appeals of refusals;
- lists requests and appeals past their deadline.

Opt-outs need no authentication: see [laravel-rust-us-privacy-opt-out](https://github.com/jeffersongoncalves/laravel-rust-us-privacy-opt-out).

Rust port of [jeffersongoncalves/laravel-us-privacy-requests](https://github.com/jeffersongoncalves/laravel-us-privacy-requests).

> Laravel for Rust is in beta (0.x). This crate follows it and may break with it until 1.0.
>
> This crate gives you tooling. It does not make you compliant on its own.

## Installation

```toml
[dependencies]
laravel-rust-us-privacy = { git = "https://github.com/jeffersongoncalves/laravel-rust-us-privacy" }
laravel-rust-us-privacy-requests = { git = "https://github.com/jeffersongoncalves/laravel-rust-us-privacy-requests" }
```

```rust
providers.add(UsPrivacyServiceProvider::new().model(/* ... */).model(/* Order */));
providers.add(UsPrivacyRequestsServiceProvider::new().related("Order", "user_id")); // migration + command
```

| Env | Default | |
|---|---|---|
| `US_PRIVACY_REQUESTS_FALLBACK_DEADLINE` | `45 days` | Only for a state without a law in force; the others follow their state law |
| `US_PRIVACY_REQUESTS_DISK` | default disk | Where exports go. Keep it private |
| `US_PRIVACY_REQUESTS_DIRECTORY` | `us-privacy/requests` | |

## Usage

```rust
use laravel_rust_us_privacy_requests::{self as requests, RequestType, Requester};

let mut request = requests::open(RequestType::Access, None, Requester::default(), Some("CO")).await?;
request.rules();                                     // Colorado's law (None state: strictest)
request.is_right_granted();                          // does Colorado grant it?
requests::verify(&mut request, Some(&ana)).await?;   // required before fulfil
requests::fulfil(&mut request, Some("Sent by email")).await?; // access/portability: export; delete: anonymize
requests::extend(&mut request, "Complex").await?;    // once, by the state's extension
requests::complete(&mut request, Some("Done")).await?; // types answered by hand
requests::reject(&mut request, "Exempt").await?;

requests::appeal(&mut request, Some("I disagree")).await?;       // every state but Utah
requests::extend_appeal(&mut request, "Complex").await?;          // Colorado, Oregon, Minnesota
requests::decide_appeal(&mut request, false, "Denied. Contact the attorney general at ...").await?;
// granted: pending again, due by the appeal deadline

requests::overdue().await?;
requests::appeal_overdue().await?;
```

Types: `access`, `correct`, `delete`, `portability`, `third_parties` (Oregon, Delaware, Minnesota, Maryland), `profiling` (Minnesota). Statuses: `pending`, `appealed`, `completed`, `rejected`.

```bash
your-app us-privacy:requests-overdue
```

## Errors

Every function returns `laravel::Result`. These are errors: fulfilling an unauthenticated request or a type answered by hand, extending twice or after the deadline, appealing an open request or one from a state without appeals, and deciding without a pending appeal. Differences from the PHP package: no events (call `overdue`/`appeal_overdue` from your schedule), and related models are declared with `.related(model, column)` instead of a `ResolvesConsumer` contract.

## Testing

```bash
cargo test
```

On Windows, run the database tests in Docker (`rust:1`); SQLite paths on `D:\` trip the test database.

## License

The MIT License (MIT). See [LICENSE](LICENSE.md).
