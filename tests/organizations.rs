//! With laravel-organization's guard on, as an app with its `OrganizationServiceProvider` has it:
//! each organization has boards of its own, and the package's upserts get past the guard.

#![cfg(feature = "organization")]

mod common;

use common::{User, application, boards, cluster_with, organization, user};
use laravel_leaderboard::prelude::*;
use laravel_organization::OrganizationServiceProvider;
use laravel_organization::prelude::*;

impl HasOrganizations for User {}

#[tokio::test]
async fn each_organization_has_its_own_records_and_periods() {
    let (bow, leith) = (organization(1, "Bow"), organization(2, "Leith"));
    let cluster = cluster_with(1, |url, _| {
        application(url)
            .with_env("ORGANIZATION_PROJECTS", "false")
            .with_providers(|providers| {
                providers.add(OrganizationServiceProvider::<User>::new());
                providers.add(boards());
            })
    })
    .await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            let taylor = &taylor;
            let submit = |score| move || Leaderboard::of("weekly").submit(taylor, score);
            let bows = bow.execute(submit(10)).await.unwrap();
            let leiths = leith.execute(submit(20)).await.unwrap();
            assert!(
                bows.changed && leiths.changed,
                "a record of its own in each"
            );
            assert_eq!((bows.record.organization_id, bows.record.score), (1, 10));
            assert_eq!(
                (leiths.record.organization_id, leiths.record.score),
                (2, 20)
            );
            let better = bow.execute(submit(15)).await.unwrap();
            assert_eq!(
                (better.record.id, better.record.score),
                (bows.record.id, 15)
            );

            let records = leith.execute(|| Record::scoped().get()).await.unwrap();
            assert_eq!(
                records.len(),
                1,
                "the other organization's record isn't here"
            );
            assert_eq!(records[0].score, 20);
            let periods = bow
                .execute(|| LeaderboardPeriod::scoped().get())
                .await
                .unwrap();
            assert_eq!(periods.len(), 1);
            assert_eq!(
                (periods[0].organization_id, periods[0].period.as_str()),
                (1, bows.record.period.as_str())
            );

            // The guard refuses an app's own read without the scope.
            let refused = bow.execute(|| Record::query().get()).await.unwrap_err();
            assert!(refused.to_string().contains("organization"), "{refused}");
        })
        .await;
}
