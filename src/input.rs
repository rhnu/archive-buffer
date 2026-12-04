use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;

use crate::engine::Input as Reader;
use crate::i18n::tr;
use crate::source::Source;

/// The handler can only open logical names belonging to this volume set. Each
/// stream has its own cursor, whether the bytes live on disk or in a parent archive.
#[derive(Clone)]
pub(crate) struct Volumes(Arc<BTreeMap<String, Source>>);

impl Volumes {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn named(sources: impl IntoIterator<Item = (String, Source)>) -> io::Result<Self> {
        let mut map = BTreeMap::new();
        for (name, source) in sources {
            if map.insert(name.to_lowercase(), source).is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    tr!("input-ambiguous-volume-name", name = name),
                ));
            }
        }
        Ok(Self(Arc::new(map)))
    }

    pub(crate) fn open(&self, name: &str) -> io::Result<Option<Reader>> {
        Ok(self
            .0
            .get(&name.to_lowercase())
            .map(|s| Box::new(s.open_cursor()) as Reader))
    }
}

/// Retains the primary stream and any named sibling streams for this archive.
#[derive(Clone)]
pub(crate) struct Input {
    pub name: String,
    pub source: Source,
    pub volumes: Volumes,
}
