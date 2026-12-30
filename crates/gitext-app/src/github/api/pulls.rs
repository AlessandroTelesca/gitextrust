//! The API of pull requests: the open ones, their discussion and diff, comments, closing and
//! creating them.

use serde_json::{Value, json};

use super::{Api, Failure, Listed, Repository, hidden, line, unreadable};
use crate::github::remotes::{self, Slug};
use crate::http::Error;

/// The text of a description, a comment or a commit message is cut here.
const BODY: usize = 100_000;
/// A larger diff is not shown.
const DIFF_LIMIT: u64 = 16 * 1024 * 1024;
const DIFF: &str = "application/vnd.github.diff";

/// One end of a pull request.
#[derive(Clone, Debug)]
pub(crate) struct Side {
    /// The branch, if its name is one git can be given.
    pub(crate) branch: Option<String>,
    /// `None` once the repository is deleted.
    pub(crate) repository: Option<Repository>,
}

#[derive(Clone, Debug)]
pub(crate) struct PullRequest {
    pub(crate) number: u64,
    pub(crate) title: String,
    pub(crate) body: String,
    /// The login of who opened it, as it is shown.
    pub(crate) author: String,
    /// Seconds since the unix epoch.
    pub(crate) created: Option<i64>,
    /// Where it comes from.
    pub(crate) head: Side,
}

impl PullRequest {
    fn read(value: &Value, host: &str) -> Option<Self> {
        let head = &value["head"];
        Some(Self {
            number: value["number"].as_u64().filter(|&n| n > 0)?,
            title: line(&value["title"]),
            body: block(&value["body"]),
            author: line(&value["user"]["login"]),
            created: time(&value["created_at"]),
            head: Side {
                branch: head["ref"]
                    .as_str()
                    .filter(|name| remotes::valid_branch(name))
                    .map(str::to_owned),
                repository: Repository::read(&head["repo"], host),
            },
        })
    }

    /// The local branch "Fetch to pr/ branch" writes.
    pub(crate) fn fetch_branch(&self) -> Option<String> {
        let head = self.head.branch.as_ref()?;
        Some(format!("pr/n{}_{head}", self.number))
    }
}

/// An entry of a discussion: the description, a commit or a comment.
#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub(crate) author: String,
    pub(crate) created: Option<i64>,
    pub(crate) body: String,
    /// Of a commit.
    pub(crate) sha: Option<String>,
}

/// Everything said about a pull request, in time order.
#[derive(Clone, Debug, Default)]
pub(crate) struct Discussion {
    pub(crate) entries: Vec<Entry>,
    /// The server has more commits or comments than were read.
    pub(crate) more: bool,
}

/// A pull request that was created.
#[derive(Clone, Debug)]
pub(crate) struct NewPullRequest {
    pub(crate) number: u64,
    /// Its web page.
    pub(crate) url: String,
}

impl Api {
    fn repo_path(slug: &Slug, rest: &str) -> String {
        format!("repos/{}/{rest}", slug.full_name())
    }

    pub(crate) fn pull_requests(&self, slug: &Slug) -> Result<Listed<PullRequest>, Failure> {
        let path = Self::repo_path(slug, "pulls?state=open&per_page=100");
        let listed = self.list(&path, None)?;
        let read = |v: &Value| PullRequest::read(v, &self.host);
        Ok(Listed {
            items: listed.items.iter().filter_map(read).collect(),
            more: listed.more,
        })
    }

    /// The description, the commits and the comments (GE's `ForceReload`).
    pub(crate) fn discussion(
        &self,
        slug: &Slug,
        pull_request: &PullRequest,
    ) -> Result<Discussion, Failure> {
        let number = pull_request.number;
        let path = Self::repo_path(slug, &format!("pulls/{number}/commits?per_page=100"));
        let commits = self.list(&path, None)?;
        let path = Self::repo_path(slug, &format!("issues/{number}/comments?per_page=100"));
        let comments = self.list(&path, None)?;
        let mut entries = vec![Entry {
            author: pull_request.author.clone(),
            created: pull_request.created,
            body: pull_request.body.clone(),
            sha: None,
        }];
        entries.extend(commits.items.iter().map(|c| {
            let commit = &c["commit"];
            Entry {
                author: line(&commit["author"]["name"]),
                created: time(&commit["author"]["date"]),
                body: block(&commit["message"]),
                sha: Some(line(&c["sha"])),
            }
        }));
        entries.extend(comments.items.iter().map(|c| Entry {
            author: line(&c["user"]["login"]),
            created: time(&c["created_at"]),
            body: block(&c["body"]),
            sha: None,
        }));
        // Stable: entries of one second keep their order.
        entries.sort_by_key(|e| e.created);
        Ok(Discussion {
            entries,
            more: commits.more || comments.more,
        })
    }

    /// The changes as git writes them.
    pub(crate) fn pull_request_diff(&self, slug: &Slug, number: u64) -> Result<Vec<u8>, Failure> {
        let path = Self::repo_path(slug, &format!("pulls/{number}"));
        let client = self.client(DIFF)?.with_limit(DIFF_LIMIT);
        match client.get(&path) {
            Err(Error::TooLarge) => Err(Failure::other(
                "The diff is too large to show here. Fetch the pull request to look at it.",
            )),
            answer => Ok(self.answer(answer)?.body),
        }
    }

    pub(crate) fn comment(&self, slug: &Slug, number: u64, text: &str) -> Result<(), Failure> {
        let path = Self::repo_path(slug, &format!("issues/{number}/comments"));
        self.post(&path, &json!({ "body": text })).map(|_| ())
    }

    pub(crate) fn close_pull_request(&self, slug: &Slug, number: u64) -> Result<(), Failure> {
        let path = Self::repo_path(slug, &format!("pulls/{number}"));
        self.patch(&path, &json!({ "state": "closed" })).map(|_| ())
    }

    /// The names of the branches that git can be given, sorted without regard to case.
    pub(crate) fn branches(&self, slug: &Slug) -> Result<Listed<String>, Failure> {
        let path = Self::repo_path(slug, "branches?per_page=100");
        let listed = self.list(&path, None)?;
        let mut items: Vec<String> = listed
            .items
            .iter()
            .filter_map(|b| b["name"].as_str())
            .filter(|name| remotes::valid_branch(name))
            .map(str::to_owned)
            .collect();
        items.sort_by_cached_key(|name| name.to_lowercase());
        Ok(Listed {
            items,
            more: listed.more,
        })
    }

    /// Ask to merge `head` (`login:branch`) into the branch `base` of `slug`.
    pub(crate) fn create_pull_request(
        &self,
        slug: &Slug,
        head: &str,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<NewPullRequest, Failure> {
        let path = Self::repo_path(slug, "pulls");
        let data = json!({ "title": title, "head": head, "base": base, "body": body });
        let value = self.post(&path, &data)?;
        let number = value["number"].as_u64().filter(|&n| n > 0);
        let number = number.ok_or_else(unreadable)?;
        // Made from what is known, not from what the server says where to go.
        let url = format!("https://{}/{}/pull/{number}", slug.host, slug.full_name());
        Ok(NewPullRequest { number, url })
    }
}

/// A string of the server as a text of several lines.
fn block(value: &Value) -> String {
    let text = value.as_str().unwrap_or_default();
    let shown = text.chars().filter(|&c| c != '\r').map(|c| match c {
        '\n' => c,
        // A tab is a control character too, and has no glyph.
        c if hidden(c) => ' ',
        c => c,
    });
    let text: String = shown.take(BODY).collect();
    text.trim_end().to_owned()
}

/// `2026-12-30T10:20:30Z`, or with an offset such as `+01:00`, as seconds since the unix epoch.
fn time(value: &Value) -> Option<i64> {
    let text = value.as_str()?;
    let number = |from: usize, to: usize| -> Option<i64> {
        let digits = text.get(from..to)?;
        digits.bytes().all(|b| b.is_ascii_digit()).then_some(())?;
        digits.parse().ok()
    };
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Howard Hinnant's days_from_civil.
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let at = days * 86_400 + hour * 3600 + minute * 60 + second;
    // After the seconds: perhaps a fraction, then `Z` or the offset.
    let rest = text.get(19..)?;
    let rest = rest.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match rest.as_bytes().first() {
        Some(b'+' | b'-') => {
            let from = text.len() - rest.len();
            let seconds = number(from + 1, from + 3)? * 3600 + number(from + 4, from + 6)? * 60;
            if rest.starts_with('-') {
                -seconds
            } else {
                seconds
            }
        }
        _ => 0,
    };
    Some(at - offset)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fmt::format_civil;

    #[test]
    fn times_of_the_server_are_understood() {
        for (text, utc) in [
            ("1970-01-01T00:00:00Z", "1970-01-01 00:00:00"),
            ("2026-12-30T10:20:30Z", "2026-12-30 10:20:30"),
            ("2000-02-29T23:59:59.123Z", "2000-02-29 23:59:59"),
            ("2026-01-01T00:30:00+01:00", "2025-12-31 23:30:00"),
            ("2026-03-05T12:00:00-05:30", "2026-03-05 17:30:00"),
        ] {
            let at = time(&json!(text)).unwrap();
            assert_eq!(format_civil(at, 0), utc, "{text}");
        }
        for bad in [
            "",
            "soon",
            "2026-13-01T00:00:00Z",
            "2026-1-1T0:0:0Z",
            "é026-01-01",
        ] {
            assert_eq!(time(&json!(bad)), None, "{bad}");
        }
    }

    #[test]
    fn descriptions_keep_their_lines_and_lose_what_hides_text() {
        let odd = json!("<b>a</b>\r\n\tb\u{1b}[31m\u{202e}c\n\n");
        assert_eq!(block(&odd), "<b>a</b>\n b [31m c");
    }
}
