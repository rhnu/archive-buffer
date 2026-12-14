use anyhow::{Context, Result};

use crate::budget::Budget;
use crate::engine::{Archive, Engine, EngineError, EngineErrorKind};
use crate::format::Format;
use crate::i18n::tr;
use crate::input::Input;
use crate::probe::{self, Candidate};

/// Owns the streams needed to reopen this layer, including after a password retry.
pub(crate) struct Located {
    pub input: Input,
    pub format: Format,
}

impl Located {
    pub fn open<'e>(
        &self,
        engine: &'e Engine,
        password: Option<&str>,
    ) -> Result<Archive<'e>, EngineError> {
        engine.open(
            self.format,
            Box::new(self.input.source.open_cursor()),
            &self.input.name,
            password,
            &mut |name| self.input.volumes.open(name),
        )
    }

    fn probe<'e>(self, engine: &'e Engine) -> Result<Opened<'e>, EngineError> {
        let archive = match self.open(engine, None) {
            Ok(archive) => Some(archive),
            Err(error)
                if matches!(
                    error.kind(),
                    EngineErrorKind::PasswordRequired | EngineErrorKind::MissingVolume
                ) =>
            {
                None
            }
            Err(error) => return Err(error),
        };
        Ok(Opened {
            location: self,
            archive,
        })
    }
}

/// Retain a confirmed handler for its first extraction and the input for password retries.
pub(crate) struct Opened<'e> {
    pub location: Located,
    pub archive: Option<Archive<'e>>,
}

impl<'e> Opened<'e> {
    pub fn attempt<'a>(
        &'a mut self,
        engine: &'e Engine,
        budget: &'a Budget,
        password: Option<&'a str>,
    ) -> Attempt<'a, 'e> {
        let archive = self.archive.take().and_then(|mut archive| {
            archive
                .prepare_extract_password(password)
                .then_some(archive)
        });
        Attempt {
            location: &self.location,
            engine,
            budget,
            password,
            archive,
        }
    }
}

/// A failed attempt drops its handler. A parent closed for probing can reopen on demand.
pub(crate) struct Attempt<'a, 'e> {
    location: &'a Located,
    pub engine: &'e Engine,
    budget: &'a Budget,
    password: Option<&'a str>,
    pub archive: Option<Archive<'e>>,
}

impl<'e> Attempt<'_, 'e> {
    pub fn format(&self) -> Format {
        self.location.format
    }

    pub fn reader(&mut self) -> Result<&mut Archive<'e>> {
        Ok(match &mut self.archive {
            Some(archive) => archive,
            slot @ None => {
                self.budget.preflight(1)?;
                slot.insert(self.location.open(self.engine, self.password)?)
            }
        })
    }

    pub fn locate_child(&mut self, input: Input) -> Result<Option<Opened<'e>>> {
        self.archive = None;
        locate(self.engine, input, self.budget)
    }
}

/// Raw Brotli has no signature. An empty TAR is made of zero blocks.
/// Both need a file name hint before the decoder can confirm the contents.
pub(crate) fn hinted_format(name: &str) -> Option<Format> {
    if Format::stream_hint(name) == Some(Format::Brotli) {
        Some(Format::Brotli)
    } else if name
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("tar"))
    {
        Some(Format::Tar)
    } else {
        None
    }
}

fn at(input: &Input, candidate: Candidate) -> Result<Located> {
    let remaining = input
        .source
        .length()
        .checked_sub(candidate.offset)
        .with_context(|| tr!("location-candidate-offset-outside-input"))?;
    let length = candidate.extent.unwrap_or(remaining).min(remaining);
    Ok(Located {
        input: Input {
            source: input.source.subrange(candidate.offset, length)?,
            name: input.name.clone(),
            volumes: input.volumes.clone(),
        },
        format: candidate.format,
    })
}

/// Confirm candidates with the actual decoder. A locked header or an explicit request
/// for another volume already identifies a container, but does not prove it is complete.
pub(crate) fn locate<'e>(
    engine: &'e Engine,
    input: Input,
    budget: &Budget,
) -> Result<Option<Opened<'e>>> {
    budget.preflight(1)?;
    // A ZIP directory inside a TAR can look like an embedded archive. Resolve these
    // start-only formats first, including when the file was renamed to .zip.
    let head = probe::head(&input.source)?;
    if let Some(candidate) = head
        && (candidate.format == Format::Tar || candidate.format.is_stream())
    {
        return Ok(Some(at(&input, candidate)?.probe(engine)?));
    }
    let lower = input.name.to_ascii_lowercase();
    let suffix = lower.rsplit('.').next().unwrap_or("");
    // The .zip end volume can start in compressed data, without a local file header.
    let zip_name = suffix == "zip"
        || suffix
            .strip_prefix('z')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()));
    if zip_name {
        let native = Located {
            input: input.clone(),
            format: Format::Zip,
        };
        match native.probe(engine) {
            Ok(mut opened) => {
                // Use the extent of the ZIP the native handler actually selected. Its directory
                // offsets can include an executable stub, which must then stay in the range.
                if input.source.has_separable_storage()
                    && input.volumes.is_empty()
                    && let Some(archive) = &opened.archive
                    && let Some((offset, length)) = archive.zip_range(input.source.length())?
                {
                    opened.location.input.source = input.source.subrange(offset, length)?;
                    // The old native cursor still owns all the original chunks.
                    opened.archive = None;
                }
                return Ok(Some(opened));
            }
            Err(e)
                if matches!(
                    e.kind(),
                    EngineErrorKind::Io | EngineErrorKind::Resource | EngineErrorKind::Engine
                ) =>
            {
                return Err(e.into());
            }
            _ => (),
        }
    }
    let mut failure = None;
    let result = probe::visit(&input.source, head, |candidate| {
        let offset = candidate.offset;
        let strong = candidate.extent.is_some() || candidate.format != Format::Zip || offset == 0;
        let archive = at(&input, candidate)?;
        match archive.probe(engine) {
            Ok(opened) => Ok(Some(opened)),
            Err(e) if e.kind() == EngineErrorKind::Mismatch => Ok(None),
            Err(e)
                if matches!(
                    e.kind(),
                    EngineErrorKind::Corrupt | EngineErrorKind::Unsupported
                ) =>
            {
                if strong && failure.is_none() {
                    failure = Some(e);
                }
                Ok(None)
            }
            Err(e) => Err(e.into()),
        }
    })?;
    if result.is_some() {
        return Ok(result);
    }
    if let Some(error) = failure {
        return Err(error)
            .with_context(|| tr!("location-candidate-open-failed", name = input.name));
    }
    if let Some(format) = hinted_format(&input.name) {
        let located = Located { input, format };
        return Ok(Some(located.probe(engine)?));
    }
    Ok(None)
}
