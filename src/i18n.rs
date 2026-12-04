use std::sync::LazyLock;

use i18n_embed::{
    DesktopLanguageRequester,
    fluent::{FluentLanguageLoader, fluent_language_loader},
    unic_langid::LanguageIdentifier,
};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "i18n"]
struct Translations;

/// Load application messages using the same desktop preferences as clap's formatter.
pub(crate) static MESSAGES: LazyLock<FluentLanguageLoader> =
    LazyLock::new(|| load(&DesktopLanguageRequester::requested_languages()));

fn load(languages: &[LanguageIdentifier]) -> FluentLanguageLoader {
    let loader = fluent_language_loader!();
    i18n_embed::select(&loader, &Translations, languages)
        .expect("application translations are embedded at build time");
    // Match clap's formatter on Windows Terminal and keep paths directly copyable.
    loader.set_use_isolating(false);
    loader
}

/// Format named values as display strings to preserve exact byte counts and native error codes.
macro_rules! tr {
    ($id:expr $(,)?) => {
        $crate::i18n::MESSAGES.get($id)
    };
    ($id:expr, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::i18n::MESSAGES.get_args($id, ::std::collections::HashMap::from([
            $((stringify!($name), ($value).to_string())),+
        ]))
    };
}

pub(crate) use tr;

#[cfg(test)]
mod tests;
