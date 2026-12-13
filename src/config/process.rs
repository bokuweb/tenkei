use super::{ConfigError, RunConfig, Settings};
use std::{
    env,
    sync::{LazyLock, Mutex},
};

static DEFAULT: LazyLock<Settings> = LazyLock::new(Settings::default);
static PROCESS: Mutex<ProcessState> = Mutex::new(ProcessState {
    settings: SettingsState::Initial,
    run: RunState::Pending,
});

enum SettingsState {
    Initial,
    ObservedDefault,
    Installed(Settings),
}

#[derive(Default)]
enum RunState {
    #[default]
    Pending,
    Ready(RunConfig),
    Observed(RunConfig),
}

struct ProcessState {
    settings: SettingsState,
    run: RunState,
}

impl ProcessState {
    fn use_settings(&mut self) -> &Settings {
        if matches!(self.settings, SettingsState::Initial) {
            self.settings = SettingsState::ObservedDefault;
        }
        match &self.settings {
            SettingsState::Installed(settings) => settings,
            _ => &DEFAULT,
        }
    }

    fn install(&mut self, settings: Settings) -> Result<(), ConfigError> {
        let next = settings.read_with(lookup)?;
        if matches!(self.settings, SettingsState::ObservedDefault) && settings != *DEFAULT {
            return Err(ConfigError::DefaultsAlreadyRead);
        }
        let run = match &self.run {
            RunState::Observed(previous) => {
                if previous.selection != next.selection || previous.calibration != next.calibration
                {
                    return Err(ConfigError::ReplayAlreadySelected);
                }
                RunState::Observed(next)
            }
            _ => RunState::Ready(next),
        };
        self.settings = SettingsState::Installed(settings);
        self.run = run;
        Ok(())
    }

    fn read(&mut self) -> Result<RunConfig, ConfigError> {
        let run = match std::mem::take(&mut self.run) {
            RunState::Ready(config) | RunState::Observed(config) => config,
            RunState::Pending => self.use_settings().read_with(lookup)?,
        };
        self.run = RunState::Observed(run.clone());
        Ok(run)
    }
}

fn lookup(name: &str) -> Result<Option<String>, ConfigError> {
    match env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err(ConfigError::EnvironmentEncoding(name.to_owned())),
    }
}

/// Validate and install the native process settings before any oracle reads them.
/// Once observed, the seed, replay route, and calibration selector are locked.
pub fn configure_process(settings: Settings) -> Result<(), ConfigError> {
    PROCESS
        .lock()
        .expect("oracle config lock poisoned")
        .install(settings)
}

/// Read the native process snapshot, using the default settings on its first read.
pub fn read_process() -> Result<RunConfig, ConfigError> {
    PROCESS.lock().expect("oracle config lock poisoned").read()
}

/// Check a property against the process registry without reading a replay selection.
pub fn assert_registered_process(property: &str) -> Result<(), ConfigError> {
    PROCESS
        .lock()
        .expect("oracle config lock poisoned")
        .use_settings()
        .assert_registered(property)
}

/// Get a variable name with the process's configured prefix.
pub fn process_variable_name(setting: &str) -> String {
    PROCESS
        .lock()
        .expect("oracle config lock poisoned")
        .use_settings()
        .variable_name(setting)
}
