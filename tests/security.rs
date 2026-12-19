//! What the first release's security review found, each refused now, and the bearer-token recipe
//! the README gives game clients, which keeps CSRF for browsers.

mod common;

use common::{Cluster, User, application, boards, cluster_with, error, user};
use laravel::Application;
use laravel::auth::{Auth, Authenticate, RequestGuard};
use laravel::foundation::ApplicationBuilder;
use laravel::http::middleware::PreventRequestForgery;
use laravel::http::{Middleware, Next, Request, Response};
use laravel::model;
use laravel::routing::Params;
use laravel::testing::{MakesHttpRequests, TestRequest};
use laravel_leaderboard::prelude::*;
use serde_json::{Value, json};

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
                "error": "invalid_leaderboard_input",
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

/// The app's own guard for game clients, which signs a player in by their bearer token. Here a
/// token is `game-token-{id}`; an app looks up a hash of a token it issued.
struct GameTokens;

impl RequestGuard for GameTokens {
    type User = User;

    async fn user(&self, request: &Request) -> laravel::Result<Option<User>> {
        let id = request
            .bearer_token()
            .and_then(|token| token.strip_prefix("game-token-"))
            .and_then(|id| id.parse::<u64>().ok());
        match id {
            Some(id) => User::query().filter(User::id.eq(id)).first().await,
            None => Ok(None),
        }
    }
}

/// The README's recipe, in the `web` group in place of `PreventRequestForgery`: a request with a
/// bearer token and no cookie is a game client, signed in by its token with no CSRF token, as it
/// has no session for another site to ride; any other request is a browser's, checked as before.
#[derive(Default)]
struct GameClients(PreventRequestForgery);

impl Middleware for GameClients {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        if request.bearer_token().is_some() && request.header("cookie").is_none() {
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

    // A browser, signed in with the session guard: another site's page can't submit for it, even
    // with a bearer token beside its cookie.
    let browser = app.get(format!("/sign-in/{}", ada.id)).await;
    browser.assert_ok();
    let from = |site: &str| {
        mine(app, "kills", json!({ "score": 20 }))
            .with_cookies_from(&browser)
            .header("sec-fetch-site", site)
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
        [(ada.id.cast_signed(), 20), (bo.id.cast_signed(), 10)]
    );
}

#[cfg(feature = "organization")]
mod organizations {
    use laravel_organization::OrganizationServiceProvider;
    use laravel_organization::prelude::*;

    use super::*;

    impl HasOrganizations for User {}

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
