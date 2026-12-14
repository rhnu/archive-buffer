use crate::{display, i18n::tr};
use indicatif::HumanBytes;
use std::io::{self, IsTerminal, Write};

/// Read one answer from standard input; redirected input is also usable by scripts.
pub(crate) fn answer(prompt: &str) -> io::Result<String> {
    let mut stderr = io::stderr().lock();
    if io::stdin().is_terminal() {
        write!(stderr, "{prompt}")?;
    } else {
        writeln!(stderr, "{}", prompt.trim_end())?;
    }
    stderr.flush()?;
    drop(stderr);
    let mut line = String::new();
    if io::stdin().read_line(&mut line)? == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            tr!("input-ended"),
        ));
    }
    while line.ends_with(['\r', '\n']) {
        line.pop();
    }
    Ok(line)
}

/// Hide typed passwords in a terminal and read redirected passwords one line at a time.
pub(crate) fn password(layer: usize, name: &str) -> io::Result<String> {
    let prompt = tr!(
        "password-prompt",
        layer = layer,
        name = display::single_line(name)
    );
    if io::stdin().is_terminal() {
        rpassword::prompt_password(&prompt)
    } else {
        answer(&prompt)
    }
}
/// Resolve ambiguous inner slices by index without exporting them to disk.
pub(crate) fn volume_order(files: &[&crate::engine::Entry]) -> io::Result<Option<Vec<usize>>> {
    eprintln!("{}", tr!("volume-order-instructions"));
    for (index, entry) in files.iter().enumerate() {
        let size = entry
            .size
            .map_or_else(|| "?".to_owned(), |n| HumanBytes(n).to_string());
        eprintln!(
            "  {}",
            tr!(
                "volume-order-entry",
                index = index + 1,
                path = display::single_line(&entry.path),
                size = size
            )
        );
    }
    loop {
        let line = answer(&tr!("volume-order-prompt"))?;
        if line.trim() == "0" {
            return Ok(None);
        }
        if let Some(order) = parse_order(&line, files.len()) {
            return Ok(Some(order));
        }
        display::warning(&tr!("volume-order-invalid", count = files.len()));
    }
}

fn parse_order(line: &str, count: usize) -> Option<Vec<usize>> {
    let mut seen = vec![false; count];
    let mut order = Vec::new();
    for item in line
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|part| !part.is_empty())
    {
        let index = item.parse::<usize>().ok()?.checked_sub(1)?;
        let used = seen.get_mut(index)?;
        if *used {
            return None;
        }
        *used = true;
        order.push(index);
    }
    (order.len() == count).then_some(order)
}
