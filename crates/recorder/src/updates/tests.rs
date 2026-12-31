use super::*;

fn checked(available: Option<Release>) -> Outcome {
    Ok(Feed::Checked {
        available,
        etag: Some(r#"W/"def456""#.to_owned()),
    })
}

fn release(tag: &str) -> Release {
    Release::parse(tag).unwrap()
}

#[test]
fn preview_checks_consider_stable_and_preview_tags_in_any_order() {
    let data = br#"[
        {"tag_name":"v1.0.0-preview.9","draft":false,"prerelease":true},
        {"tag_name":"v1.0.0-preview.10","draft":false,"prerelease":true,
         "html_url":"https://example.invalid", "assets":[{"browser_download_url":"https://example.invalid/app.exe"}]},
        {"tag_name":"v3.0.0","draft":true,"prerelease":false},
        {"tag_name":"nightly","draft":false,"prerelease":false},
        {"tag_name":"v0.9.0","draft":false,"prerelease":false}
    ]"#;
    let found = newest(data, &release("1.0.0-preview.8")).unwrap().unwrap();
    assert_eq!(found, release("v1.0.0-preview.10"));
    assert_eq!(
        found.page(),
        "https://github.com/ihyajb/reclip/releases/tag/v1.0.0-preview.10"
    );
    assert_eq!(newest(data, &found), Ok(None));
    assert_eq!(newest(data, &release("1.0.0-preview.11")), Ok(None));
    assert_eq!(
        newest(
            br#"[{"tag_name":"v1.0.0","draft":false,"prerelease":false}]"#,
            &found
        ),
        Ok(Some(release("v1.0.0")))
    );
}

#[test]
fn stable_checks_reject_both_kinds_of_prerelease() {
    let data = br#"[
        {"tag_name":"v5.0.0","draft":false,"prerelease":true},
        {"tag_name":"v4.0.0-rc.1","draft":false,"prerelease":false},
        {"tag_name":"v1.9.0","draft":false,"prerelease":false},
        {"tag_name":"1.10.0","draft":false,"prerelease":false},
        {"tag_name":"v1.2.0","draft":false,"prerelease":false}
    ]"#;
    assert_eq!(newest(data, &release("1.0.0")), Ok(Some(release("1.10.0"))));
    assert_eq!(newest(data, &release("1.10.0+custom")), Ok(None));
    assert_eq!(newest(b"[]", &release("1.10.0")), Ok(None));
}

#[test]
fn rate_limits_server_and_payload_errors_never_look_like_success() {
    for code in [403, 429] {
        assert_eq!(check_status(code), Err(Failure::RateLimited));
    }
    for code in [0, 201, 301, 302, 404, 500] {
        assert_eq!(check_status(code), Err(Failure::Unavailable));
    }
    assert_eq!(check_status(200), Ok(()));
    for data in [
        "invalid",
        "{}",
        "[{}]",
        r#"[{"tag_name":"v2.0.0","prerelease":false}]"#,
    ] {
        assert_eq!(
            newest(data.as_bytes(), &release("1.0.0")),
            Err(Failure::Unavailable)
        );
    }
    let mut large = vec![b' '; MAX_BODY];
    large.extend_from_slice(b"[]");
    assert_eq!(newest(&large, &release("1.0.0")), Err(Failure::Unavailable));
}

#[test]
fn one_in_flight_and_a_late_result_cannot_resurrect_a_cancelled_check() {
    let root = tempfile::tempdir().unwrap();
    let mut checker = Checker::load(&root.path().join("settings.json"));
    let first = checker.begin().unwrap();
    assert!(checker.begin().is_none());
    assert_eq!(checker.info().status, CheckStatus::Checking);
    checker.disable();
    let manual = checker.begin().unwrap();
    checker.finish(first, checked(Some(release("8.0.1"))));
    assert_eq!(checker.info().status, CheckStatus::Checking);
    assert!(!checker.path.exists());
    checker.finish(manual, checked(None));
    let info = checker.info();
    assert_eq!(info.status, CheckStatus::Idle);
    assert!(info.last_checked.is_some());
    assert!(info.available.is_none());
    checker.finish(first, checked(Some(release("8.0.1"))));
    assert_eq!(checker.info(), info);
}

#[test]
fn automatic_checks_wait_a_day_across_restarts_and_leave_settings_untouched() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("settings.json");
    fs::write(&path, b"unchanged").unwrap();
    let mut checker = Checker::load(&path);
    assert!(!checker.due());
    let id = checker.begin().unwrap();
    checker.finish(id, checked(None));
    let reopened = Checker::load(&path);
    assert!(!reopened.due());
    let tried = reopened.cache.attempted;
    assert_eq!(reopened.cache.delay(tried), INTERVAL);
    assert_eq!(
        reopened.cache.delay(tried + 23 * 3600),
        Duration::from_secs(3600)
    );
    assert_eq!(reopened.cache.delay(tried + 25 * 3600), STARTUP_DELAY);
    assert_eq!(fs::read(&path).unwrap(), b"unchanged");
}

#[test]
fn dismissals_survive_restarts_and_errors_but_only_for_the_current_release() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("settings.json");
    let mut checker = Checker::load(&path);
    let id = checker.begin().unwrap();
    let a = release("v800.0.1");
    let b = release("v800.0.2");
    checker.finish(id, checked(Some(a.clone())));
    checker.dismiss(&a);
    let mut again = Checker::load(&path);
    assert!(again.info().dismissed);
    let id = again.begin().unwrap();
    again.finish(id, Err(Failure::Unavailable));
    assert_eq!(again.info().status, CheckStatus::Failed);
    assert!(again.info().dismissed);
    let id = again.begin().unwrap();
    again.finish(id, checked(Some(a.clone())));
    assert!(again.info().dismissed);
    let id = again.begin().unwrap();
    again.finish(id, checked(Some(b.clone())));
    again.dismiss(&a);
    assert!(!again.info().dismissed);
    assert_eq!(again.info().available, Some(b));
}

#[test]
fn a_release_that_did_not_start_is_never_installed_unasked_again() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("settings.json");
    let mut checker = Checker::load(&path);
    let bad = release("v800.0.1");
    let id = checker.begin().unwrap();
    assert!(checker.finish(id, checked(Some(bad.clone()))));
    assert!(!checker.finish(id, checked(None)));
    assert_eq!(checker.installable(), Some(&bad));
    checker.mark_broken(bad.clone());
    let mut checker = Checker::load(&path);
    assert_eq!(checker.installable(), None);
    // It is still offered, and the next release is installed again.
    assert_eq!(checker.available(), Some(&bad));
    let id = checker.begin().unwrap();
    checker.finish(id, checked(Some(release("v800.0.2"))));
    assert_eq!(checker.installable(), Some(&release("v800.0.2")));
}

#[test]
fn withdrawing_or_retagging_a_release_cannot_revive_an_old_reminder() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("settings.json");
    let mut checker = Checker::load(&path);
    let skipped = release("v800.0.5");
    let id = checker.begin().unwrap();
    checker.finish(id, checked(Some(skipped.clone())));
    checker.dismiss(&skipped);
    let id = checker.begin().unwrap();
    checker.finish(id, checked(None));
    for tag in ["800.0.4", "800.0.5+build.1", "v800.0.5"] {
        let mut checker = Checker::load(&path);
        let id = checker.begin().unwrap();
        checker.finish(id, checked(Some(release(tag))));
        assert!(checker.info().dismissed, "{tag}");
    }
    let mut checker = Checker::load(&path);
    let id = checker.begin().unwrap();
    checker.finish(id, checked(Some(release("v800.0.6"))));
    assert!(!checker.info().dismissed);
}

#[test]
fn invalid_stale_or_future_cache_cannot_suppress_new_release_checks() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("updates.json");
    let now = 1_750_000_000;
    fs::write(&path, b"broken").unwrap();
    assert_eq!(Cache::load(&path, now).attempted, 0);
    let mut cache = Cache {
        installed: "0.0.1".into(),
        attempted: now,
        checked: Some(now),
        available: Some(release("999.1.2")),
        ..Cache::default()
    };
    config::store_json(&path, &cache).unwrap();
    assert_eq!(Cache::load(&path, now).available, None);
    cache.installed = VERSION.into();
    config::store_json(&path, &cache).unwrap();
    assert_eq!(Cache::load(&path, now - 1).attempted, 0);
    assert_eq!(Cache::load(&path, now).attempted, now);
    cache.available = Some(Release::installed());
    config::store_json(&path, &cache).unwrap();
    assert_eq!(Cache::load(&path, now).available, None);
}

#[test]
fn only_validated_entity_tags_can_be_reused_for_conditional_checks() {
    let ok = r#"W/"def456""#;
    let valid = response(200, b"[]", Some(ok.into()), false);
    assert_eq!(valid, checked(None));
    assert!(valid_etag(r#""abc123""#));
    assert_eq!(response(304, b"", None, false), Err(Failure::Unavailable));
    assert_eq!(response(304, b"", None, true), Ok(Feed::Unchanged));
    for input in ["", "unquoted", "*", "\"abc\"\r\nCookie: test", "\"x\""] {
        assert!(!valid_etag(input));
        let cache = Cache {
            checked: Some(1),
            etag: Some(input.to_owned()),
            ..Cache::default()
        };
        assert_eq!(cache.etag(), None);
    }
}

#[test]
fn unchanged_response_refreshes_the_check_time_without_restoring_a_dismissal() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("settings.json");
    let mut checker = Checker::load(&path);
    let available = release("801.2.3");
    let id = checker.begin().unwrap();
    checker.finish(id, checked(Some(available.clone())));
    checker.dismiss(&available);
    let mut checker = Checker::load(&path);
    assert_eq!(checker.cache.etag(), Some(r#"W/"def456""#));
    checker.cache.checked = Some(1);
    let id = checker.begin().unwrap();
    checker.finish(id, Ok(Feed::Unchanged));
    assert!(checker.cache.checked.unwrap() > 1);
    assert!(checker.info().dismissed);
    assert_eq!(checker.info().available, Some(available));
}

#[test]
#[ignore = "makes two public requests to GitHub. Run explicitly when online"]
fn github_conditional_check() {
    let first = transport::get(None).expect("read public releases");
    let Feed::Checked {
        etag: Some(tag), ..
    } = first
    else {
        panic!("expected GitHub to supply an entity tag")
    };
    let next = transport::get(Some(&tag)).expect("repeat the same check");
    assert_eq!(next, Feed::Unchanged);
}
