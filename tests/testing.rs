//! The assertions for an app's tests: each passes on what the board has in its current period and
//! organization, and panics saying where the test asked and what it found.

mod common;

use std::future::Future;
use std::pin::Pin;

use common::{Cluster, cluster, team, user};
use laravel_leaderboard::Leaderboard;
use laravel_leaderboard::testing::{assert_not_ranked, assert_rank, assert_score};

/// What `check` panicked with on the cluster's server, or `None` when it passed.
async fn panic_of(
    cluster: &Cluster,
    check: Pin<Box<dyn Future<Output = ()> + Send>>,
) -> Option<String> {
    let app = cluster.app().clone();
    let outcome = tokio::spawn(async move { app.scope(async || check.await).await }).await;
    outcome.err().map(|error| {
        *error
            .into_panic()
            .downcast::<String>()
            .expect("a panic's message")
    })
}

/// `message` without the place it starts with, which must be in this file: the assertions name
/// the test's line, not the package's.
fn here(message: String) -> String {
    let (asked, said) = message.split_once(": ").expect("where the test asked");
    assert!(asked.starts_with(concat!(file!(), ":")), "{message}");
    said.to_owned()
}

#[tokio::test]
async fn assert_score_passes_on_the_score_and_says_what_it_found_otherwise() {
    let cluster = cluster(1).await;
    let (ada, bo) = cluster
        .on(0, async || {
            let (ada, bo) = (user("Ada").await, user("Bo").await);
            Leaderboard::of("kills").submit(&ada, 90).await.unwrap();
            (ada, bo)
        })
        .await;

    let passes = ada.clone();
    let check = Box::pin(async move { assert_score(&passes, "kills", 90).await });
    assert_eq!(panic_of(&cluster, check).await, None);

    let other = ada.clone();
    let line = line!() + 1;
    let check = Box::pin(async move { assert_score(&other, "kills", 120).await });
    let message = panic_of(&cluster, check).await.unwrap();
    assert!(
        message.starts_with(&format!("{}:{line}:", file!())),
        "{message}"
    );
    assert_eq!(
        here(message),
        format!(
            r#"users {} on "kills" in its only period has the score 90, not 120"#,
            ada.id
        )
    );
    let none = bo.clone();
    let check = Box::pin(async move { assert_score(&none, "kills", 10).await });
    assert_eq!(
        here(panic_of(&cluster, check).await.unwrap()),
        format!(
            r#"users {} on "kills" in its only period has no record, so no score of 10"#,
            bo.id
        )
    );
    let check = Box::pin(async move { assert_score(&bo, "nope", 10).await });
    assert!(
        here(panic_of(&cluster, check).await.unwrap()).starts_with(r#"No board is named "nope""#)
    );
}

#[tokio::test]
async fn assert_rank_passes_on_the_rank_and_says_what_it_found_otherwise() {
    let cluster = cluster(1).await;
    let (ada, bo, cy, reds) = cluster
        .on(0, async || {
            let (ada, bo, cy, reds) = (
                user("Ada").await,
                user("Bo").await,
                user("Cy").await,
                team("Reds").await,
            );
            let kills = Leaderboard::of("kills");
            kills.submit(&ada, 90).await.unwrap();
            kills.submit(&bo, 50).await.unwrap();
            kills.submit(&reds, 70).await.unwrap();
            (ada, bo, cy, reds)
        })
        .await;

    let (first, third, second) = (ada.clone(), bo.clone(), reds.clone());
    let check = Box::pin(async move {
        assert_rank(&first, "kills", 1).await;
        assert_rank(&second, "kills", 2).await;
        assert_rank(&third, "kills", 3).await;
    });
    assert_eq!(panic_of(&cluster, check).await, None, "a team ranks too");

    let wrong = bo.clone();
    let check = Box::pin(async move { assert_rank(&wrong, "kills", 1).await });
    assert_eq!(
        here(panic_of(&cluster, check).await.unwrap()),
        format!(
            r#"users {} on "kills" in its only period ranks 3 with 50, not 1"#,
            bo.id
        )
    );
    let check = Box::pin(async move { assert_rank(&cy, "kills", 4).await });
    assert!(
        panic_of(&cluster, check)
            .await
            .unwrap()
            .ends_with(r#"on "kills" in its only period has no record, so no rank of 4"#)
    );
}

#[tokio::test]
async fn assert_not_ranked_passes_without_a_record_and_says_the_score_otherwise() {
    let cluster = cluster(1).await;
    let (ada, cy) = cluster
        .on(0, async || {
            let (ada, cy) = (user("Ada").await, user("Cy").await);
            Leaderboard::of("kills").submit(&ada, 90).await.unwrap();
            (ada, cy)
        })
        .await;

    let check = Box::pin(async move { assert_not_ranked(&cy, "kills").await });
    assert_eq!(panic_of(&cluster, check).await, None);
    let ranked = ada.clone();
    let check = Box::pin(async move { assert_not_ranked(&ranked, "kills").await });
    assert_eq!(
        here(panic_of(&cluster, check).await.unwrap()),
        format!(
            r#"users {} on "kills" in its only period has a record, with the score 90"#,
            ada.id
        )
    );
}

#[tokio::test]
async fn the_assertions_read_the_current_period() {
    let cluster = cluster(1).await;
    cluster.travel_to("2026-12-15T12:00:00Z");
    let ada = cluster
        .on(0, async || {
            let ada = user("Ada").await;
            Leaderboard::of("weekly").submit(&ada, 40).await.unwrap();
            assert_score(&ada, "weekly", 40).await;
            assert_rank(&ada, "weekly", 1).await;
            ada
        })
        .await;

    cluster.travel_to("2026-12-22T12:00:00Z");
    let next_week = ada.clone();
    let check = Box::pin(async move { assert_not_ranked(&next_week, "weekly").await });
    assert_eq!(panic_of(&cluster, check).await, None);
    let check = Box::pin(async move { assert_score(&ada, "weekly", 40).await });
    assert!(
        panic_of(&cluster, check)
            .await
            .unwrap()
            .ends_with(r#"on "weekly" in 2026-12-21T00:00Z has no record, so no score of 40"#)
    );
}

#[cfg(feature = "organization")]
mod organizations {
    use laravel_organization::OrganizationServiceProvider;
    use laravel_organization::prelude::*;

    use super::*;
    use crate::common::{User, application, boards, cluster_with, organization};

    impl HasOrganizations for User {}

    #[tokio::test]
    async fn the_assertions_read_the_current_organization() {
        let cluster = cluster_with(1, |url, _| {
            application(url)
                .with_env("ORGANIZATION_PROJECTS", "false")
                .with_providers(|providers| {
                    providers.add(OrganizationServiceProvider::<User>::new());
                    providers.add(boards());
                })
        })
        .await;
        let (bow, leith) = (organization(1, "Bow"), organization(2, "Leith"));
        cluster
            .on(0, async || {
                let ada = user("Ada").await;
                let ada = &ada;
                bow.execute(async || {
                    Leaderboard::of("kills").submit(ada, 90).await?;
                    assert_score(ada, "kills", 90).await;
                    assert_rank(ada, "kills", 1).await;
                    Ok(())
                })
                .await
                .unwrap();
                leith
                    .execute(async || {
                        assert_not_ranked(ada, "kills").await;
                        Ok(())
                    })
                    .await
                    .unwrap();
            })
            .await;
    }

    #[tokio::test]
    async fn in_organization_asserts_as_another_organization_from_outside_any() {
        let cluster = cluster_with(1, |url, _| {
            application(url)
                .with_env("ORGANIZATION_PROJECTS", "false")
                .with_providers(|providers| {
                    providers.add(OrganizationServiceProvider::<User>::new());
                    providers.add(boards());
                })
        })
        .await;
        let (bow, leith) = (organization(1, "Bow"), organization(2, "Leith"));
        let ada = cluster
            .on(0, async || {
                let ada = user("Ada").await;
                bow.execute(|| Leaderboard::of("kills").submit(&ada, 90))
                    .await
                    .unwrap();
                assert_score(&ada, "kills", 90).in_organization(&bow).await;
                assert_rank(&ada, "kills", 1).in_organization(&bow).await;
                assert_not_ranked(&ada, "kills")
                    .in_organization(&leith)
                    .await;
                ada
            })
            .await;

        let line = line!() + 2;
        let check = Box::pin(async move {
            assert_score(&ada, "kills", 90)
                .in_organization(&leith)
                .await;
        });
        let message = panic_of(&cluster, check).await.unwrap();
        assert!(
            message.starts_with(&format!("{}:{line}:", file!())),
            "{message}"
        );
        assert!(
            message.ends_with("has no record, so no score of 90"),
            "{message}"
        );
    }
}
