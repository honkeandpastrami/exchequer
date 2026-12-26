//! Which releases work with each version of the database. `deploy/versions`
//! takes it from the git tags; a release puts it in its images, as
//! `EXCHEQUER_VERSIONS`.

/// `database first last` for each version of the database.
#[derive(Debug, Default, Clone)]
pub struct Versions(Vec<(i64, String, String)>);

impl Versions {
    /// The image's; empty outside one.
    #[must_use]
    pub fn from_env() -> Self {
        Self::parse(&std::env::var("EXCHEQUER_VERSIONS").unwrap_or_default())
    }

    /// Lines, or parts between commas; what isn't one is left out.
    #[must_use]
    pub fn parse(s: &str) -> Self {
        let line = |l: &str| {
            let mut w = l.split_whitespace();
            let schema = w.next()?.parse().ok()?;
            Some((schema, w.next()?.to_owned(), w.next()?.to_owned()))
        };
        Self(s.split([',', '\n']).filter_map(line).collect())
    }

    /// The first and the last release that work with a database.
    #[must_use]
    pub fn of(&self, schema: i64) -> Option<(&str, &str)> {
        self.0
            .iter()
            .find(|(s, ..)| *s == schema)
            .map(|(_, first, last)| (first.as_str(), last.as_str()))
    }

    /// The same in words: `3.6.0 to 3.7.3`.
    #[must_use]
    pub fn range(&self, schema: i64) -> Option<String> {
        self.of(schema).map(|(first, last)| {
            if first == last {
                first.to_owned()
            } else {
                format!("{first} to {last}")
            }
        })
    }
}

#[cfg(test)]
mod tests;
