use tenkei::config::{ConfigError, Selection, Settings};

fn read(
    settings: &Settings,
    environment: &[(&str, &str)],
) -> Result<tenkei::config::RunConfig, ConfigError> {
    settings.read(|name| {
        environment
            .iter()
            .find_map(|(key, value)| (name == *key).then(|| (*value).to_owned()))
    })
}

#[test]
fn selects_one_registered_property_unit_and_calibration() {
    let settings = Settings::new("TEAM", Some(&["todo", "notes"]), &["OLD_SEED"]).unwrap();
    let run = read(
        &settings,
        &[
            ("TEAM_SEED", "-23"),
            ("TEAM_PATH", "0:00023:1"),
            ("TEAM_PROPERTY", "todo"),
            ("TEAM_UNIT", "generated"),
            ("TEAM_CALIBRATION", "duplicate"),
            ("TEAM_RUNS_MULTIPLIER", "0x2"),
            ("TEAM_REPLAY_WITNESS", "log.json"),
            ("TEAM_REPLAY_WITNESS_MODE", "same-process"),
            ("ORACLE_PATH", "unrelated"),
        ],
    )
    .unwrap();
    assert_eq!(
        run.selection,
        Selection::Replay {
            seed: -23,
            path: "0:00023:1".to_owned(),
            property: "todo".to_owned(),
            unit: Some("generated".to_owned()),
        }
    );
    assert_eq!(run.campaign_seed(), Some(-23));
    assert_eq!(run.runs(20), Ok(40));
    assert_eq!(run.runs(usize::MAX), Err(ConfigError::RunCountOverflow));
    assert_eq!(run.witness.as_deref(), Some("log.json"));
    assert_eq!(run.witness_mode.as_deref(), Some("same-process"));
    assert!(run.selects_property(&["notes", "todo"]));
    assert!(!run.selects_property(&[]));
    assert!(!run.selects_property(&["notes"]));
    assert!(run.selects_unit("todo", Some("generated")));
    assert!(!run.selects_unit("notes", Some("generated")));
    assert!(!run.selects_unit("todo", None));
    assert!(
        run.validate_replay_unit("todo", &["generated", "large"])
            .is_ok()
    );
    assert!(run.validate_replay_unit("notes", &[]).is_ok());
    assert!(matches!(
        run.validate_replay_unit("todo", &[]),
        Err(ConfigError::InvalidUnit { .. })
    ));
    assert!(run.selects_calibration("todo", "duplicate"));
    assert!(!run.selects_calibration("notes", "duplicate"));
    assert!(!run.selects_calibration("todo", "missing"));
}

#[test]
fn a_seed_only_changes_randomness_and_keeps_every_registration_selected() {
    let settings = Settings::default();
    let broad = read(
        &settings,
        &[
            ("ORACLE_SEED", " \u{FEFF}2e2 "),
            ("ORACLE_CALIBRATION", "one"),
        ],
    )
    .unwrap();
    assert_eq!(broad.selection, Selection::Broad { seed: Some(200) });
    assert!(broad.selects_property(&[]));
    assert!(broad.selects_property(&["todo"]));
    assert!(broad.selects_unit("notes", None));
    assert!(broad.selects_unit("todo", Some("generated")));
    assert!(broad.selects_calibration("todo", "another"));
    assert_eq!(broad.runs(20), Ok(20));

    let replay = read(
        &settings,
        &[
            ("ORACLE_SEED", "7"),
            ("ORACLE_PATH", "4"),
            ("ORACLE_PROPERTY", "todo"),
        ],
    )
    .unwrap();
    assert!(replay.validate_replay_unit("todo", &[]).is_ok());
    assert!(replay.selects_unit("todo", None));
    assert!(matches!(
        replay.validate_replay_unit("todo", &["generated"]),
        Err(ConfigError::InvalidUnit { selected: None, .. })
    ));
}

#[test]
fn invalid_replay_input_is_rejected_instead_of_running_the_full_campaign() {
    let settings = Settings::new("TEAM", Some(&["todo"]), &["OLD_SEED"]).unwrap();
    assert!(matches!(
        Settings::new("team", None, &[]),
        Err(ConfigError::InvalidPrefix(_))
    ));
    assert!(matches!(
        Settings::new("TEAM", Some(&["todo", "todo"]), &[]),
        Err(ConfigError::DuplicateProperty(_))
    ));
    assert_eq!(
        read(&settings, &[("OLD_SEED", ""), ("TEAM_SEED", "7")]),
        Err(ConfigError::RetiredVariables(vec!["OLD_SEED".to_owned()]))
    );

    for (environment, error) in [
        (&[("TEAM_PATH", "1")][..], "TEAM_PATH requires TEAM_SEED"),
        (
            &[("TEAM_PROPERTY", "todo")],
            "TEAM_PROPERTY requires TEAM_PATH",
        ),
        (
            &[("TEAM_UNIT", "generated")],
            "TEAM_UNIT requires TEAM_PROPERTY",
        ),
        (
            &[("TEAM_SEED", "3"), ("TEAM_PATH", "1")],
            "TEAM_PATH requires TEAM_PROPERTY",
        ),
        (
            &[("TEAM_SEED", "3"), ("TEAM_PATH", "1::2")],
            "TEAM_PATH must contain colon-separated nonnegative integers",
        ),
        (
            &[("TEAM_SEED", "3"), ("TEAM_PATH", " ")],
            "TEAM_PATH must be nonempty",
        ),
        (
            &[
                ("TEAM_SEED", "3"),
                ("TEAM_PATH", "1"),
                ("TEAM_PROPERTY", "other"),
            ],
            "unknown oracle property \"other\"",
        ),
        (
            &[("TEAM_SEED", "9007199254740992")],
            "TEAM_SEED must be an integer",
        ),
        (&[("TEAM_SEED", "0.5")], "TEAM_SEED must be an integer"),
        (
            &[("TEAM_RUNS_MULTIPLIER", "0")],
            "TEAM_RUNS_MULTIPLIER must be a positive integer",
        ),
    ] {
        assert_eq!(read(&settings, environment).unwrap_err().to_string(), error);
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod process {
    use std::{env, process::Command};

    use super::*;
    use tenkei::config::{
        assert_registered_process, configure_process, process_variable_name, read_process,
    };

    fn isolated(test: &str, environment: &[(&str, &str)]) -> bool {
        if env::var("TENKEI_CONFIG_TEST_CHILD").as_deref() == Ok(test) {
            return false;
        }
        let child = Command::new(env::current_exe().unwrap())
            .args(["--exact", test])
            .env_clear()
            .env("TENKEI_CONFIG_TEST_CHILD", test)
            .envs(environment.iter().copied())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&child.stdout);
        assert!(
            child.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&child.stderr),
        );
        true
    }

    #[test]
    fn process_configuration_is_transactional_and_locks_the_observed_selection() {
        if isolated(
            "process::process_configuration_is_transactional_and_locks_the_observed_selection",
            &[
                ("ORACLE_PATH", "unrelated"),
                ("TEAM_SEED", "7"),
                ("TEAM_PATH", "1:2"),
                ("TEAM_PROPERTY", "todo"),
                ("TEAM_CALIBRATION", "duplicate"),
                ("OTHER_SEED", "7"),
                ("OTHER_PATH", "1:2"),
                ("OTHER_PROPERTY", "todo"),
                ("OTHER_CALIBRATION", "duplicate"),
                ("OTHER_RUNS_MULTIPLIER", "3"),
                ("DRIFT_SEED", "7"),
                ("DRIFT_PATH", "1:2"),
                ("DRIFT_PROPERTY", "todo"),
                ("DRIFT_CALIBRATION", "missing"),
                ("BROKEN_PATH", "1"),
            ],
        ) {
            return;
        }

        configure_process(Settings::new("TEAM", Some(&["todo"]), &[]).unwrap()).unwrap();
        assert_eq!(process_variable_name("PATH"), "TEAM_PATH");
        assert_registered_process("todo").unwrap();
        assert!(assert_registered_process("notes").is_err());
        assert_eq!(read_process().unwrap().campaign_seed(), Some(7));
        assert!(configure_process(Settings::new("BROKEN", None, &[]).unwrap()).is_err());
        assert_eq!(process_variable_name("PATH"), "TEAM_PATH");
        assert_eq!(
            configure_process(Settings::new("DRIFT", None, &[]).unwrap()),
            Err(ConfigError::ReplayAlreadySelected)
        );
        assert!(assert_registered_process("notes").is_err());
        configure_process(Settings::new("OTHER", None, &[]).unwrap()).unwrap();
        assert_eq!(process_variable_name("PATH"), "OTHER_PATH");
        assert_eq!(read_process().unwrap().runs(20), Ok(60));
        assert_registered_process("notes").unwrap();
    }

    #[test]
    fn registration_access_also_observes_the_default_configuration() {
        if isolated(
            "process::registration_access_also_observes_the_default_configuration",
            &[],
        ) {
            return;
        }
        assert_registered_process("todo").unwrap();
        assert_eq!(
            configure_process(Settings::new("TEAM", None, &[]).unwrap()),
            Err(ConfigError::DefaultsAlreadyRead)
        );
    }
}
