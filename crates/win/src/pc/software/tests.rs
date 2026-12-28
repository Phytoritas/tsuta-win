use super::*;

fn authorized(labels: &[&str]) -> Software {
    let mut app = Software::sample("Atlas", "Studio", "1");
    app.authorize(Identity {
        path: "Atlas".into(),
        date: "2026-12-27".into(),
        size: "2 MB".into(),
        registration: None,
        verbs: labels.iter().map(|label| (verb(label).unwrap(), (*label).into())).collect(),
    });
    app
}

#[test]
fn merge_registrations_without_dropping_distinct_versions() {
    let mut list = Applications::default();
    for (name, publisher, version) in [
        ("Tsuta Win", "Phytoritas", "0.3.2"),
        ("tsuta win", "PHYTORITAS", "0.3.2"),
        ("Tsuta Win", "Phytoritas", "0.3.1"),
        ("Atlas", "", ""),
        ("Beta", "Studio", ""),
        ("Gamma", "", "2"),
    ] {
        list.add(Software::sample(name, publisher, version));
    }
    let rows: Vec<_> = list.0.into_values().map(|app| (app.name, app.detail)).collect();
    assert_eq!(
        rows,
        [
            ("Atlas".into(), "".into()),
            ("Beta".into(), "Studio".into()),
            ("Gamma".into(), "2".into()),
            ("Tsuta Win".into(), "Phytoritas · 0.3.1".into()),
            ("Tsuta Win".into(), "Phytoritas · 0.3.2".into()),
        ]
    );
}

#[test]
fn shell_labels_are_exact_and_combined_is_one_operation() {
    for (english, korean, kind) in [
        ("&Uninstall", "제거(&U)", Verb::Remove),
        ("Uninstall/Change", "제거/변경(&U)", Verb::Combined),
        ("&Change...", "변경(&C)", Verb::Change),
        ("R&epair", "복구(&E)", Verb::Repair),
    ] {
        assert_eq!(verb(english), Some(kind));
        assert_eq!(verb(korean), Some(kind));
    }
    for text in ["", "Open", "Repair all", "제거 도구", "Uninstall /quiet", "&&Change", "Run as administrator", "Properties"]
    {
        assert_eq!(verb(text), None);
    }
    let app = authorized(&["제거/변경(&U)", "복구(&E)"]);
    assert!(app.combined && app.can_remove && !app.can_change && app.can_repair);
    assert!(app.permitted(Verb::Combined));
    assert!(!app.permitted(Verb::Remove));
    assert!(verify(&app, &app, Verb::Change).is_err());
    assert!(verify(&app, &app, Verb::Repair).is_ok());
}

#[test]
fn duplicate_rows_or_verbs_never_choose_the_first_action() {
    let mut apps = Applications::default();
    apps.add(authorized(&["Remove", "Change"]));
    apps.add(authorized(&["Uninstall", "Repair"]));
    let row = apps.0.into_values().next().unwrap();
    assert!(row.identity.is_none());
    assert!(!row.can_remove && !row.can_change && !row.can_repair);
    let row = authorized(&["Uninstall", "Remove", "Repair"]);
    assert!(!row.can_remove && row.can_repair);
}

#[test]
fn stale_confirmation_cannot_change_which_item_or_verb_is_used() {
    let selected = authorized(&["Uninstall", "Change"]);
    assert!(verify(&selected, &selected, Verb::Change).is_ok());
    for change in 0..6 {
        let mut current = selected.clone();
        match change {
            0 => current.version.push('2'),
            1 => current.publisher.clear(),
            2 => current.identity.as_mut().unwrap().path.push('2'),
            3 => current.identity.as_mut().unwrap().size.clear(),
            4 => current.identity.as_mut().unwrap().date.clear(),
            _ => current = authorized(&["Remove", "Change"]),
        }
        assert_eq!(verify(&selected, &current, Verb::Remove).unwrap_err().kind(), io::ErrorKind::NotFound);
    }
}

#[test]
fn a_second_confirmation_cannot_queue_an_operation_while_the_first_is_in_flight() {
    exclusively(|| {
        let nested = exclusively(|| panic!("must not launch a second operation"));
        assert_eq!(nested.unwrap_err().kind(), io::ErrorKind::ResourceBusy);
        Ok(())
    })
    .unwrap();
    assert!(exclusively(|| Ok(())).is_ok());
}

#[test]
fn no_preview_or_fallback_row_can_dispatch() {
    let mut app = Software::sample("Atlas", "Studio", "1");
    app.can_remove = true;
    app.can_change = true;
    app.can_repair = true;
    for result in [manage_software(&app, false), manage_software(&app, true), repair_software(&app)] {
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Unsupported);
    }
}

#[test]
fn install_date_is_not_guessed_from_a_localized_or_impossible_value() {
    assert_eq!(date("20240229").as_deref(), Some("2024-02-29"));
    assert_eq!(date("2026-12-09").as_deref(), Some("2026-12-09"));
    for bad in ["", "20260229", "19000229", "20261301", "20261200", "01/02/2026", "프로그램"] {
        assert_eq!(date(bad), None);
    }
}

#[test]
fn native_rows_are_named_sorted_and_unique_without_logging_private_data() {
    let rows = software();
    assert!(rows.iter().all(|app| !app.name.trim().is_empty()));
    assert!(rows.windows(2).all(|pair| pair[0].key() < pair[1].key()));
}

#[test]
#[ignore = "read-only local Programs and Features coverage, prints counts only"]
fn native_program_verb_counts() {
    let registry = registry::read();
    let rows = programs::list(&registry).expect("Programs and Features enumeration failed");
    let again = programs::list(&registry::read()).expect("Programs and Features recheck failed");
    let counts = |kind| rows.iter().filter(|row| row.permitted(kind)).count();
    let stable = rows.iter().filter(|row| again.contains(row)).count();
    println!(
        "programs={} uninstall={} combined={} change={} repair={} stable={} with_size={} with_date={}",
        rows.len(),
        counts(Verb::Remove),
        counts(Verb::Combined),
        counts(Verb::Change),
        counts(Verb::Repair),
        stable,
        rows.iter().filter(|r| r.size_kib.is_some()).count(),
        rows.iter().filter(|r| !r.installed.is_empty()).count(),
    );
    assert!(!rows.is_empty());
    assert!(rows.iter().all(|app| !app.combined || (app.can_remove && !app.can_change)));
}
