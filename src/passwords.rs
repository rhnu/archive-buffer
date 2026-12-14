use crate::capture::ItemFailure;
use crate::engine::{EngineError, EngineErrorKind, ItemResult};
use crate::i18n::tr;
use crate::{display, terminal};
use anyhow::{Error, Result};
use std::{fmt, io};

pub(crate) struct Passwords {
    candidates: Vec<String>,
}

/// Retain the input error as typed context on the original decoder failure.
#[derive(Debug)]
struct PasswordReadError(io::Error);

impl fmt::Display for PasswordReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&tr!("password-read-failed", error = self.0))
    }
}

/// Some encrypted data failures have no distinct wrong-password status. Keep the
/// decoder's diagnosis when asking for another password.
fn needs_password(error: &Error) -> bool {
    error.chain().any(|cause| {
        if let Some(engine) = cause.downcast_ref::<EngineError>() {
            return matches!(
                engine.kind(),
                EngineErrorKind::PasswordRequired | EngineErrorKind::WrongPassword
            );
        }
        let item = cause.downcast_ref::<ItemFailure>().or_else(|| {
            cause
                .downcast_ref::<io::Error>()
                .and_then(|e| e.get_ref())
                .and_then(|e| e.downcast_ref::<ItemFailure>())
        });
        item.is_some_and(|item| {
            item.result == ItemResult::WrongPassword
                || (item.encrypted
                    && matches!(item.result, ItemResult::DataError | ItemResult::CrcError))
        })
    })
}

impl Passwords {
    /// Start with the command-line password, if supplied, and reuse passwords across layers.
    pub fn new(initial: Option<String>) -> Self {
        Self {
            candidates: initial.into_iter().collect(),
        }
    }

    pub fn retry<T>(
        &mut self,
        depth: usize,
        name: &str,
        mut operation: impl FnMut(Option<&str>) -> Result<T>,
    ) -> Result<T> {
        let mut known = self.candidates.iter().rev();
        let mut password = known.next().cloned();
        loop {
            match operation(password.as_deref()) {
                Ok(value) => {
                    if let Some(p) = password
                        && !self.candidates.contains(&p)
                    {
                        self.candidates.push(p);
                    }
                    return Ok(value);
                }
                Err(error) if needs_password(&error) => {
                    if let Some(p) = known.next() {
                        password = Some(p.clone());
                    } else {
                        password = Some(display::suspend(|| {
                            if password.is_some() {
                                display::warning(&tr!(
                                    "password-retry",
                                    layer = depth,
                                    name = display::single_line(name),
                                    error = format_args!("{error:#}")
                                ));
                            }
                            terminal::password(depth, name).map_err(|input_error| {
                                error.context(PasswordReadError(input_error))
                            })
                        })?);
                    }
                }
                Err(error) => return Err(error),
            }
        }
    }
}

#[cfg(test)]
mod tests;
