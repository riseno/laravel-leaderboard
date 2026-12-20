//! What the first release's security review found, each refused now, and the bearer-token recipe
//! the README gives game clients, which keeps CSRF for browsers.

mod common;

use common::{Cluster, GameTokens, User, application, boards, cluster_with, error, user};
use laravel::Application;
use laravel::auth::{Auth, Authenticate};
use laravel::foundation::ApplicationBuilder;
use laravel::http::middleware::PreventRequestForgery;
use laravel::http::{Middleware, Next, Request, Response};
use laravel::model;
use laravel::routing::Params;
use laravel::testing::{MakesHttpRequests, TestRequest};
use laravel_leaderboard::prelude::*;
use serde_json::{Value, json};

const SERVER_KEY: &str = "security-server-key-4f1a9c7e2b6d8a0c3e5f";

/// An app with the routes, whose players sign in with the session guard.
fn app(url: &str) -> ApplicationBuilder {
    let app = application(url)
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_providers(|providers| {
            providers.add(
                boards()
                    .board(
                        Leaderboard::define("quiz")
                            .max(100)
                            .subscore_min(0)
                            .subscore_max(1_000),
                    )
                    .board(Leaderboard::define("total").increment())
                    .routes::<User>(),
            );
        });
    #[cfg(feature = "organization")]
    let app = app.with_middleware(|middleware, _| {
        middleware.append(organization_named);
    });
    app
}

/// With organizations, the organization a test request names, made current.
#[cfg(feature = "organization")]
#[laravel::http::middleware]
async fn organization_named(request: Request, next: Next) -> Response {
    if let Some(id) = request
        .header("x-organization-id")
        .and_then(|id| id.parse().ok())
    {
        common::organization(id, "Bow").make_current();
    }
    next.run(request).await
}

/// With organizations, the routes' player is a laravel-organization user, and the servers' route
/// takes and the reads name only the current organization's members. The organization a test
/// request names is a stand-in with no rows to be a member of, so every user is one here
/// (`tests/organizations.rs` checks the real membership).
#[cfg(feature = "organization")]
impl laravel_organization::HasOrganizations for User {
    async fn is_member_of<T: laravel_organization::Tenant>(&self, _: &T) -> laravel::Result<bool> {
        Ok(true)
    }
}

/// The player's submission to `board`, as a game client sends it, in organization 1 when there
/// are organizations.
fn mine(app: &impl MakesHttpRequests, board: &str, body: Value) -> TestRequest {
    app.post(format!("/leaderboards/{board}/me"))
        .header("accept", "application/json")
        .header("x-organization-id", "1")
        .json(body)
}

/// The records the database has on `board`, lowest owner first, in every organization.
async fn records_on(cluster: &Cluster, board: &str) -> Vec<Record> {
    cluster
        .on(0, async || {
            let records = Record::query()
                .filter(Record::board.eq(board))
                .order_by(Record::owner_id.asc())
                .get();
            #[cfg(feature = "organization")]
            let records = laravel_organization::without_organization_scope(records);
            records.await.unwrap()
        })
        .await
}

/// The scores the database has on `board`, by owner, lowest owner first.
async fn scores_on(cluster: &Cluster, board: &str) -> Vec<(i64, i64)> {
    let records = records_on(cluster, board).await;
    records
        .into_iter()
        .map(|record| (record.owner_id, record.score))
        .collect()
}

#[tokio::test]
async fn a_subscore_outside_the_boards_subscore_bounds_is_refused_so_it_cant_win_a_tie() {
    let cluster = cluster_with(1, |url, _| app(url)).await;
    let (ada, bo) = cluster
        .on(0, async || (user("Ada").await, user("Bo").await))
        .await;
    let app = cluster.app();

    mine(app, "quiz", json!({ "score": 100, "subscore": 1_000 }))
        .acting_as(&ada)
        .await
        .assert_ok();
    for subscore in [i64::MAX, 1_001, -1] {
        let refused = mine(app, "quiz", json!({ "score": 100, "subscore": subscore }))
            .acting_as(&bo)
            .await;
        refused.assert_status(422);
        assert_eq!(
            refused.json(),
            json!({
                "message": "That subscore isn't allowed on this leaderboard.",
                "error": "subscore_out_of_range",
                "subscore": subscore,
                "min": 0,
                "max": 1_000,
            })
        );
    }
    // App code and game servers are held to them too.
    let message = cluster
        .on(0, async || {
            let refused = Leaderboard::of("quiz")
                .submit(&bo, 100)
                .subscore(1_001)
                .await
                .unwrap_err();
            error(&refused).to_string()
        })
        .await;
    assert!(message.contains("bounds (0..=1000)"), "{message}");
    assert_eq!(
        scores_on(&cluster, "quiz").await,
        [(ada.id.cast_signed(), 100)]
    );
}

#[tokio::test]
async fn a_total_that_would_add_up_past_i64_is_a_422_and_changes_nothing() {
    const MIN: i64 = i64::MIN;
    const MAX: i64 = i64::MAX;
    let cluster = cluster_with(1, |url, _| app(url)).await;
    // The board, the submissions (score, subscore) that reach a limit exactly, the one past it,
    // and what its refusal says.
    let cases = [
        (
            "total",
            vec![(MAX - 1, 0), (1, 0)],
            (1, 0),
            "score past 9223372036854775807",
        ),
        (
            "total",
            vec![(MIN, 0)],
            (-1, 0),
            "score past -9223372036854775808",
        ),
        (
            "total",
            vec![(0, MAX)],
            (5, 1),
            "subscore past 9223372036854775807",
        ),
        (
            "total",
            vec![(0, MIN + 1), (0, -1)],
            (0, -1),
            "subscore past -9223372036854775808",
        ),
        (
            "lives",
            vec![(MAX, 0), (1, 0)],
            (1, 0),
            "score past -9223372036854775808",
        ),
        (
            "lives",
            vec![(-MAX, 0)],
            (-1, 0),
            "score past 9223372036854775807",
        ),
    ];
    for (board, reaching, past, says) in cases {
        let owner = cluster.on(0, async || user("Taylor").await).await;
        let submit = |(score, subscore): (i64, i64)| {
            let body = json!({ "score": score, "subscore": subscore, "metadata": { "at": score } });
            mine(cluster.app(), board, body).acting_as(&owner)
        };
        for submission in reaching {
            submit(submission).await.assert_ok();
        }
        let before = records_on(&cluster, board).await;

        let refused = submit(past).await;
        refused.assert_status(422);
        assert_eq!(
            refused.json(),
            json!({
                "message": format!("That would take the {says}, which a leaderboard can't hold."),
                "error": "invalid_leaderboard_input",
            })
        );
        assert_eq!(records_on(&cluster, board).await, before, "{board}: {says}");
    }

    let message = cluster
        .on(0, async || {
            let owner = user("Ada").await;
            let xp = Leaderboard::of("total");
            xp.submit(&owner, MAX).await.unwrap();
            error(&xp.submit(&owner, 2).await.unwrap_err()).to_string()
        })
        .await;
    assert_eq!(
        message,
        "\"total\": the record's score 9223372036854775807 plus 2 passes 9223372036854775807: bound the board's submissions with .min(..) and .max(..)"
    );
}

/// The README's recipe, in the `web` group in place of `PreventRequestForgery`: a request with a
/// bearer token is a game client, signed in by its token with no CSRF token, unless it has a
/// cookie and an `Origin`, as a browser page's request to another site has; any other request is
/// a browser's, checked as before.
#[derive(Default)]
struct GameClients(PreventRequestForgery);

impl Middleware for GameClients {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let browser = request.header("cookie").is_some() && request.header("origin").is_some();
        if request.bearer_token().is_some() && !browser {
            return Authenticate::via::<GameTokens>()
                .handle(request, next)
                .await;
        }
        self.0.handle(request, next).await
    }
}

/// Signs the user in with the session guard, as a browser's login does.
async fn sign_in(Params(id): Params<u64>, auth: Auth<User>) -> laravel::Result<&'static str> {
    let user = User::query().filter(User::id.eq(id)).first().await?;
    auth.login(&user.expect("a user")).await?;
    Ok("Signed in")
}

#[tokio::test]
async fn a_game_client_signs_in_with_its_token_and_a_browser_still_needs_its_csrf_token() {
    let token = |user: &User| format!("game-token-{}", user.id);
    let plain = cluster_with(1, |url, _| app(url)).await;
    let bo = plain.on(0, async || user("Bo").await).await;
    // A game client sends no Sec-Fetch-Site, where a test request sends same-origin, and the web
    // group reads none as it reads cross-site...
    let game = |app: &Application, score: i64, token: String| {
        mine(app, "kills", json!({ "score": score }))
            .header("sec-fetch-site", "cross-site")
            .token(token)
    };
    // ...so without the recipe it takes a game client for a browser with no CSRF token.
    game(plain.app(), 5, token(&bo)).await.assert_status(403);

    let cluster = cluster_with(1, |url, _| {
        app(url)
            .with_services(|app| {
                app.instance(GameTokens);
            })
            .with_middleware(|middleware, _| {
                middleware.web(|web| {
                    web.remove::<PreventRequestForgery>()
                        .append(GameClients::default());
                });
            })
            .with_routing(|routing, _| {
                routing.web(|route| {
                    route.get("/sign-in/{id}", sign_in);
                });
            })
    })
    .await;
    let (ada, bo) = cluster
        .on(0, async || (user("Ada").await, user("Bo").await))
        .await;
    let app = cluster.app();

    // A game client: its token, no cookie, no Sec-Fetch-Site.
    let played = game(app, 10, token(&bo)).await;
    played.assert_ok();
    assert_eq!(played.json()["data"]["record"]["owner_id"], json!(bo.id));
    app.get("/leaderboards/kills/me")
        .header("accept", "application/json")
        .header("x-organization-id", "1")
        .token(token(&bo))
        .await
        .assert_ok();
    game(app, 99, "game-token-999999".to_owned())
        .await
        .assert_status(401);
    // A game client that keeps the cookies it's given, as many HTTP stacks do, still signs in by
    // its token: it sends no Origin, which a browser sends with a page's request to another site.
    let kept = game(app, 11, token(&bo)).with_cookies_from(&played).await;
    kept.assert_ok();
    assert_eq!(kept.json()["data"]["record"]["score"], json!(11));
    app.get("/leaderboards/kills/me")
        .header("accept", "application/json")
        .header("x-organization-id", "1")
        .token(token(&bo))
        .with_cookies_from(&kept)
        .await
        .assert_ok()
        .assert_json(json!({ "data": { "owner_id": bo.id, "score": 11 } }));

    // A browser, signed in with the session guard: another site's page can't submit for it, even
    // with a bearer token beside its cookie, as the browser sends the page's Origin.
    let browser = app.get(format!("/sign-in/{}", ada.id)).await;
    browser.assert_ok();
    let from = |site: &str| {
        mine(app, "kills", json!({ "score": 20 }))
            .with_cookies_from(&browser)
            .header("sec-fetch-site", site)
            .header("origin", "https://elsewhere.example")
    };
    for forged in [from("cross-site"), from("cross-site").token(token(&bo))] {
        forged
            .await
            .assert_status(403)
            .assert_header("x-csrf-error", "token-mismatch");
    }
    from("same-origin").await.assert_ok();

    assert_eq!(
        scores_on(&cluster, "kills").await,
        [(ada.id.cast_signed(), 20), (bo.id.cast_signed(), 11)]
    );
}

/// Marks every response it's in front of, to show which routes the app's middleware is on.
#[laravel::http::middleware]
async fn marked(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert("x-marked", laravel::http::HeaderValue::from_static("yes"));
    response
}

#[tokio::test]
async fn game_clients_with_tokens_use_the_api_routes_with_no_session_and_no_csrf_token() {
    let token = |user: &User| format!("game-token-{}", user.id);
    let cluster = cluster_with(1, |url, _| {
        let app = application(url)
            .with_env("LEADERBOARD_SERVER_KEYS", SERVER_KEY)
            .with_auth(|auth, _| {
                auth.session::<model::Users<User>>();
            })
            .with_services(|app| {
                app.instance(GameTokens);
            })
            .with_providers(|providers| {
                providers.add(
                    boards()
                        .routes::<User>()
                        .tokens::<GameTokens>()
                        .middleware(marked),
                );
            })
            .with_routing(|routing, _| {
                routing.web(|route| {
                    route.get("/sign-in/{id}", sign_in);
                });
            });
        #[cfg(feature = "organization")]
        let app = app.with_middleware(|middleware, _| {
            middleware.append(organization_named);
        });
        app
    })
    .await;
    let (ada, bo) = cluster
        .on(0, async || (user("Ada").await, user("Bo").await))
        .await;
    let app = cluster.app();
    // A game client asks for nothing in particular, sends no Sec-Fetch-Site, keeps no cookie.
    let api = |method: &str, uri: &str| {
        let request = match method {
            "POST" => app.post(format!("/api/leaderboards/{uri}")),
            _ => app.get(format!("/api/leaderboards/{uri}")),
        };
        request
            .header("x-organization-id", "1")
            .header("sec-fetch-site", "cross-site")
    };

    for score in [10, 30] {
        let played = api("POST", "kills/me")
            .token(token(&bo))
            .json(json!({ "score": score }))
            .await;
        played.assert_ok().assert_header("x-marked", "yes");
        assert_eq!(
            played.header("set-cookie"),
            None,
            "no session, no CSRF cookie"
        );
        assert_eq!(played.json()["data"]["record"]["score"], json!(score));
    }
    let me = api("GET", "kills/me").token(token(&bo)).await;
    me.assert_ok();
    assert_eq!(me.header("set-cookie"), None);
    assert_eq!(
        me.json(),
        json!({ "data": {
            "rank": 1, "owner_id": bo.id, "name": "Bo", "score": 30, "subscore": 0,
            "metadata": {}, "reached_at": me.json()["data"]["reached_at"],
        } })
    );
    api("GET", "kills")
        .token(token(&bo))
        .await
        .assert_ok()
        .assert_json(json!({ "data": [{ "owner_id": bo.id, "score": 30 }], "page": 1 }));
    api("GET", "kills/around-me?n=1")
        .token(token(&bo))
        .await
        .assert_ok()
        .assert_json(json!({ "data": [{ "rank": 1, "owner_id": bo.id }] }));

    // Every refusal is JSON there, asked for or not.
    let unknown = api("GET", "kills/me").token("game-token-999999").await;
    unknown.assert_status(401);
    assert_eq!(unknown.json()["message"], json!("Unauthenticated."));
    api("POST", "nope/me")
        .token(token(&bo))
        .json(json!({ "score": 1 }))
        .await
        .assert_status(404)
        .assert_json(json!({ "error": "unknown_board" }));
    // A browser's session signs no one in there: the routes take a token only.
    let browser = app.get(format!("/sign-in/{}", ada.id)).await;
    browser.assert_ok();
    api("POST", "kills/me")
        .with_cookies_from(&browser)
        .json(json!({ "score": 50 }))
        .await
        .assert_status(401);

    // The web routes are there for browsers, and the servers' route has none of the app's
    // middleware.
    mine(app, "kills", json!({ "score": 20 }))
        .acting_as(&ada)
        .await
        .assert_ok()
        .assert_header("x-marked", "yes");
    let server = app
        .post("/leaderboards/kills/scores")
        .header("accept", "application/json")
        .header("x-organization-id", "1")
        .token(SERVER_KEY)
        .json(json!({ "player": ada.id, "score": 25 }))
        .await;
    server.assert_ok();
    assert_eq!(server.header("x-marked"), None);
    assert_eq!(
        scores_on(&cluster, "kills").await,
        [(ada.id.cast_signed(), 25), (bo.id.cast_signed(), 30)]
    );
}

#[cfg(feature = "organization")]
mod organizations {
    use laravel_organization::OrganizationServiceProvider;

    use super::*;

    #[tokio::test]
    async fn a_players_score_with_no_organization_current_is_refused_not_put_in_organization_0() {
        let cluster = cluster_with(1, |url, _| {
            app(url)
                .with_env("ORGANIZATION_PROJECTS", "false")
                .with_providers(|providers| {
                    providers.add(OrganizationServiceProvider::<User>::new());
                })
        })
        .await;
        let taylor = cluster.on(0, async || user("Taylor").await).await;

        let refused = cluster
            .app()
            .post("/leaderboards/kills/me")
            .header("accept", "application/json")
            .json(json!({ "score": 10 }))
            .acting_as(&taylor)
            .await;
        refused.assert_status(500);
        assert!(
            refused.text().contains("IdentifyOrganization"),
            "{}",
            refused.text()
        );
        assert_eq!(scores_on(&cluster, "kills").await, []);
    }
}
