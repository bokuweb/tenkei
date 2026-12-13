use std::{process::Command, slice::Iter};

#[derive(Default)]
pub struct Features {
    pub names: Vec<String>,
    pub no_defaults: bool,
}

impl Features {
    pub fn consume(
        &mut self,
        flag: &str,
        args: &mut Iter<'_, String>,
    ) -> Result<bool, &'static str> {
        match flag {
            "--no-default-features" if !self.no_defaults => self.no_defaults = true,
            "--features" => {
                let list = args.next().ok_or("expected Cargo feature names")?;
                for name in list.split(',').map(str::trim) {
                    if name.is_empty()
                        || name.starts_with('-')
                        || name.chars().any(char::is_whitespace)
                    {
                        return Err("expected comma-separated Cargo feature names");
                    }
                    self.names.push(name.into());
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub fn apply(&self, command: &mut Command) {
        if self.no_defaults {
            command.arg("--no-default-features");
        }
        if !self.names.is_empty() {
            command.arg("--features").arg(self.names.join(","));
        }
    }
}
