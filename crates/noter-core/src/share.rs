//! Share content: the scope of a call's outputs rendered for Slack, Jira or Markdown
//! (`cpt-noter-algo-core-items-today-format`), as plain text plus the rich forms for the clipboard.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;

use noter_db::rusqlite::OptionalExtension;
use noter_protocol::error::ValidationRule;
use noter_protocol::model::*;
use noter_protocol::{CallId, CoreError, ErrorCode};

use crate::settings::invalid;
use crate::speakers::speaker_name;
use crate::transcript::segments_of;
use crate::{internal, ClipboardText, Core, SaveKind};

/// What a scope renders to: the chosen format's text, the Markdown and HTML twins, and the counts.
pub(crate) struct Rendered {
    pub text: String,
    pub markdown: String,
    pub html: String,
    pub sections: u32,
    pub items: u32,
    pub unreviewed: u32,
}

/// One line of an item: its text and the facts that follow it.
struct Line {
    text: String,
    /// `Some(done)` for an action item's checkbox.
    check: Option<bool>,
    facts: Vec<String>,
    /// Evidence: the call time of each moment (v1 has no URL scheme, D17: no links, issue 1053).
    times: Vec<String>,
}

enum Block {
    Heading(String),
    /// A line of a text section's Markdown body.
    Text(String),
    Item(Line),
}

fn title(kind: SectionKind) -> &'static str {
    match kind {
        SectionKind::Summary => "Summary",
        SectionKind::Decisions => "Decisions",
        SectionKind::ActionItems => "Action items",
        SectionKind::OpenQuestions => "Open questions",
        SectionKind::PerParticipant => "Per participant",
        SectionKind::RoleReviews => "Role reviews",
        SectionKind::Risks => "Risks",
        SectionKind::CallTypeExtras => "Extras",
    }
}

fn line_of(item: &ItemView) -> Line {
    let mut facts = vec![];
    if let Some(o) = &item.owner {
        facts.push(o.display_name.clone());
    }
    if let Some(d) = &item.due {
        facts.push(format!("due {}", d.0));
    }
    if item.review == ReviewState::Suggested {
        facts.push("Not reviewed".into());
    }
    // Closed work never comes back as a to-do in what is shared, and says why (issue 1052).
    if item.status == ItemStatus::ClosedByEvidence {
        facts.push("closed by evidence".into());
    }
    let times = item
        .spans
        .iter()
        .map(|s| {
            let s0 = s.t0_ms.0 / 1000;
            format!("{}:{:02}", s0 / 60, s0 % 60)
        })
        .collect();
    Line {
        text: item.text.clone(),
        check: (item.kind == ItemKind::ActionItem).then_some(matches!(
            item.status,
            ItemStatus::Done | ItemStatus::ClosedByEvidence
        )),
        facts,
        times,
    }
}

// @cpt-algo:cpt-noter-algo-core-items-today-format:p1
pub(crate) fn render(
    outputs: &CallOutputs,
    scope: &ShareScope,
    format: ShareFormat,
) -> Result<Rendered, CoreError> {
    // @cpt-begin:cpt-noter-algo-core-items-today-format:p1:inst-format-scope
    let chosen: Vec<&OutputSection> = outputs
        .sections
        .iter()
        .filter(|s| scope.sections.is_empty() || scope.sections.contains(&s.kind))
        .collect();
    let known =
        |id: &noter_protocol::ItemId| chosen.iter().any(|s| s.items.iter().any(|i| &i.id == id));
    if !scope.item_ids.iter().all(known) {
        return Err(invalid("scope.item_ids", ValidationRule::OutOfRange));
    }
    // @cpt-end:cpt-noter-algo-core-items-today-format:p1:inst-format-scope
    // @cpt-begin:cpt-noter-algo-core-items-today-format:p1:inst-format-ready
    let ready: Vec<&OutputSection> = chosen
        .into_iter()
        .filter(|s| s.state == SectionState::Ready)
        .collect();
    // @cpt-end:cpt-noter-algo-core-items-today-format:p1:inst-format-ready
    let picked = |i: &&ItemView| {
        i.review != ReviewState::Rejected
            && (scope.item_ids.is_empty() || scope.item_ids.contains(&i.id))
    };
    // @cpt-begin:cpt-noter-algo-core-items-today-format:p1:inst-format-review
    let unreviewed = ready
        .iter()
        .flat_map(|s| s.items.iter().filter(picked))
        .filter(|i| i.review == ReviewState::Suggested)
        .count() as u32;
    if unreviewed > 0 && !scope.include_unreviewed {
        return Err(CoreError::new(
            ErrorCode::UnreviewedInScope,
            format!("{unreviewed} suggested items are not reviewed"),
        ));
    }
    // @cpt-end:cpt-noter-algo-core-items-today-format:p1:inst-format-review
    // @cpt-begin:cpt-noter-algo-core-items-today-format:p1:inst-format-render
    let (mut blocks, mut sections, mut items) = (vec![], 0, 0);
    for s in ready {
        let lines: Vec<Line> = s.items.iter().filter(picked).map(line_of).collect();
        // Choosing items chooses items only: a text section's body is not one of them.
        let body = s.body_md.as_deref().filter(|_| scope.item_ids.is_empty());
        if lines.is_empty() && body.is_none() {
            continue;
        }
        sections += 1;
        items += lines.len() as u32;
        blocks.push(Block::Heading(title(s.kind).into()));
        blocks.extend(
            body.into_iter()
                .flat_map(str::lines)
                .map(|l| Block::Text(l.into())),
        );
        blocks.extend(lines.into_iter().map(Block::Item));
    }
    if blocks.is_empty() {
        return Err(CoreError::new(
            ErrorCode::OutputsNotReady,
            "nothing to share yet",
        ));
    }
    // @cpt-end:cpt-noter-algo-core-items-today-format:p1:inst-format-render
    // @cpt-begin:cpt-noter-algo-core-items-today-format:p1:inst-format-return
    let markdown = markdown(&blocks);
    let text = match format {
        ShareFormat::Markdown => markdown.clone(),
        ShareFormat::Slack => slack(&blocks),
        ShareFormat::Jira => jira(&blocks),
    };
    Ok(Rendered {
        text,
        markdown,
        html: html(&blocks),
        sections,
        items,
        unreviewed,
    })
    // @cpt-end:cpt-noter-algo-core-items-today-format:p1:inst-format-return
}

/// Backslash before each character in `special`.
fn escape(text: &str, special: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if special.contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn entities(text: &str, quotes: bool) -> String {
    let t = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    if quotes {
        t.replace('"', "&quot;")
    } else {
        t
    }
}

/// A body line seen from another markup: a heading, a bullet or text, with `**bold**` runs apart.
enum Body<'a> {
    Heading(&'a str),
    Bullet(&'a str),
    Text(&'a str),
}

fn body_of(line: &str) -> Body<'_> {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes) && line[hashes..].starts_with(' ') {
        return Body::Heading(line[hashes + 1..].trim());
    }
    match line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
        Some(rest) => Body::Bullet(rest),
        None => Body::Text(line),
    }
}

/// `text` with its `**bold**` runs wrapped by `open`/`close` and the rest escaped by `esc`.
fn inline(text: &str, esc: &dyn Fn(&str) -> String, open: &str, close: &str) -> String {
    text.split("**")
        .enumerate()
        .map(|(n, run)| {
            if n % 2 == 1 {
                format!("{open}{}{close}", esc(run))
            } else {
                esc(run)
            }
        })
        .collect()
}

fn facts_of(l: &Line) -> String {
    if l.facts.is_empty() {
        String::new()
    } else {
        format!(" — {}", l.facts.join(", "))
    }
}

fn markdown(blocks: &[Block]) -> String {
    let mut out = vec![];
    for b in blocks {
        out.push(match b {
            Block::Heading(h) => format!("\n## {h}"),
            // Raw HTML stays out: Markdown renders the entity as the character.
            Block::Text(t) => t.replace('<', "&lt;"),
            Block::Item(l) => {
                let check = match l.check {
                    Some(true) => "[x] ",
                    Some(false) => "[ ] ",
                    None => "",
                };
                let links: String = l.times.iter().map(|t| format!(" [{t}]")).collect();
                format!(
                    "- {check}{}{}{links}",
                    escape(&l.text, "\\`*_[]<>"),
                    escape(&facts_of(l), "\\`*_[]<>")
                )
            }
        });
    }
    out.join("\n").trim_start().to_string()
}

fn slack(blocks: &[Block]) -> String {
    let esc = |t: &str| entities(t, false);
    let mut out = vec![];
    for b in blocks {
        out.push(match b {
            Block::Heading(h) => format!("\n*{}*", esc(h)),
            Block::Text(t) => match body_of(t) {
                Body::Heading(h) => format!("*{}*", esc(h)),
                Body::Bullet(x) => format!("• {}", inline(x, &esc, "*", "*")),
                Body::Text(x) => inline(x, &esc, "*", "*"),
            },
            Block::Item(l) => {
                let check = match l.check {
                    Some(true) => "☑ ",
                    Some(false) => "☐ ",
                    None => "",
                };
                let links: String = l.times.iter().map(|t| format!(" [{t}]")).collect();
                format!("• {check}{}{}{links}", esc(&l.text), esc(&facts_of(l)))
            }
        });
    }
    out.join("\n").trim_start().to_string()
}

fn jira(blocks: &[Block]) -> String {
    let esc = |t: &str| escape(t, "\\{}[]*_|~^<>");
    let mut out = vec![];
    for b in blocks {
        out.push(match b {
            Block::Heading(h) => format!("\nh2. {}", esc(h)),
            Block::Text(t) => match body_of(t) {
                Body::Heading(h) => format!("h3. {}", esc(h)),
                Body::Bullet(x) => format!("* {}", inline(x, &esc, "*", "*")),
                Body::Text(x) => inline(x, &esc, "*", "*"),
            },
            Block::Item(l) => {
                let check = match l.check {
                    Some(true) => "(/) ",
                    Some(false) => "(?) ",
                    None => "",
                };
                // brackets are link markup in Jira
                let links: String = l.times.iter().map(|t| format!(" ({t})")).collect();
                format!("* {check}{}{}{links}", esc(&l.text), esc(&facts_of(l)))
            }
        });
    }
    out.join("\n").trim_start().to_string()
}

fn html(blocks: &[Block]) -> String {
    let esc = |t: &str| entities(t, true);
    let mut out = String::new();
    let mut open = false;
    for b in blocks {
        let (list, markup) = match b {
            Block::Heading(h) => (false, format!("<h2>{}</h2>", esc(h))),
            Block::Text(t) => match body_of(t) {
                Body::Heading(h) => (false, format!("<h3>{}</h3>", esc(h))),
                Body::Bullet(x) => (
                    true,
                    format!("<li>{}</li>", inline(x, &esc, "<strong>", "</strong>")),
                ),
                Body::Text(x) if x.trim().is_empty() => (open, String::new()),
                Body::Text(x) => (
                    false,
                    format!("<p>{}</p>", inline(x, &esc, "<strong>", "</strong>")),
                ),
            },
            Block::Item(l) => {
                let links: String = l.times.iter().map(|t| format!(" [{}]", esc(t))).collect();
                (
                    true,
                    format!("<li>{}{}{links}</li>", esc(&l.text), esc(&facts_of(l))),
                )
            }
        };
        if list && !open {
            out.push_str("<ul>");
        } else if !list && open {
            out.push_str("</ul>");
        }
        open = list;
        out.push_str(&markup);
    }
    if open {
        out.push_str("</ul>");
    }
    out
}

/// What a share or export needs of the `calls` row.
struct Facts {
    title: String,
    started_at: i64,
    audio_kept: bool,
}

/// A proposed folder name and the content to export for one call.
struct ExportCall {
    id: CallId,
    name: String,
    markdown: bool,
    transcript: bool,
    audio: Vec<(String, PathBuf)>,
}

/// Content for a reserved call directory, followed by `Finish` on success.
enum ExportPayload {
    /// `call.json`: the call as the Library shows it (metadata, participants) and its items.
    CallJson {
        dir: usize,
        json: Vec<u8>,
    },
    /// `summary.md`.
    Markdown {
        dir: usize,
        /// Title, date and participants: a pasted export says which call it is (issue 1053).
        header: String,
        outputs: CallOutputs,
        scope: ShareScope,
    },
    /// `transcript.md`, `transcript.srt` and `transcript.json`.
    Transcript {
        dir: usize,
        header: String,
        segments: Vec<SegmentView>,
    },
    Audio {
        dir: usize,
        name: String,
        from: PathBuf,
    },
    Finish,
}

fn not_found() -> CoreError {
    CoreError::new(ErrorCode::NotFound, "this call no longer exists")
}

fn export_io_error(error: std::io::Error) -> CoreError {
    CoreError::new(
        ErrorCode::Internal,
        format!("cannot write the export: {error}"),
    )
}

fn audio_unavailable() -> CoreError {
    CoreError::new(
        ErrorCode::AudioDeleted,
        "the requested audio is unavailable",
    )
}

const EXPORT_MARKER: &str = ".noter-export-in-progress";

/// Owns the paths created by one export, so a failed or dropped request can clean up its work.
struct ExportFolder {
    path: PathBuf,
    marker: Option<PathBuf>,
    directories: Vec<PathBuf>,
    files: Vec<PathBuf>,
}

impl ExportFolder {
    fn open(path: PathBuf, suggested: &str) -> io::Result<Self> {
        let mut export = Self {
            path,
            marker: None,
            directories: vec![],
            files: vec![],
        };
        if let Some(parent) = export.path.parent() {
            fs::create_dir_all(parent)?;
        }
        match fs::create_dir(&export.path) {
            Ok(()) => export.directories.push(export.path.clone()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }

        // Claim the selected folder before checking that it is empty, so concurrent exports
        // cannot both write directly to it.
        let marker = export.path.join(EXPORT_MARKER);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&marker)
        {
            Ok(_) => export.marker = Some(marker),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                export.path = export.reserve_subfolder(suggested)?;
                return Ok(export);
            }
            Err(error) => return Err(error),
        }
        for entry in fs::read_dir(&export.path)? {
            if entry?.file_name() != EXPORT_MARKER {
                export.path = export.reserve_subfolder(suggested)?;
                export.clear_marker()?;
                break;
            }
        }
        Ok(export)
    }

    fn reserve_subfolder(&mut self, name: &str) -> io::Result<PathBuf> {
        let mut path = self.path.join(name);
        let mut suffix = 2;
        loop {
            match fs::create_dir(&path) {
                Ok(()) => {
                    self.directories.push(path.clone());
                    return Ok(path);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    path = self.path.join(format!("{name} {suffix}"));
                    suffix += 1;
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn create_file(&mut self, path: PathBuf) -> io::Result<File> {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        self.files.push(path);
        Ok(file)
    }

    fn clear_marker(&mut self) -> io::Result<()> {
        if let Some(marker) = &self.marker {
            fs::remove_file(marker)?;
            self.marker = None;
        }
        Ok(())
    }

    fn finish(mut self) -> io::Result<ExportResult> {
        self.clear_marker()?;
        let files = self.files.len() as u32;
        self.files.clear();
        self.directories.clear();
        Ok(ExportResult {
            path: self.path.display().to_string(),
            files,
        })
    }
}

impl Drop for ExportFolder {
    fn drop(&mut self) {
        for path in self.files.iter().rev() {
            let _ = fs::remove_file(path);
        }
        let _ = self.clear_marker();
        for path in self.directories.iter().rev() {
            let _ = fs::remove_dir(path);
        }
    }
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// A call's export folder, as the save panel suggests it: "<title> <day> <month>" ("Planning 16
/// Oct", DESIGN 2467), from the local date of `local_ms`. Finder cannot name a folder with `/`
/// or `:`, a leading dot would hide it, and the title is cut to 80 characters or 200 bytes.
fn folder_name(title: &str, id: &str, local_ms: i64) -> String {
    let date = crate::local_time::date_of(local_ms);
    let (month, day) = (&date[5..7], &date[8..10]);
    let month = MONTHS[month.parse::<usize>().unwrap_or(1).clamp(1, 12) - 1];
    let day = day.trim_start_matches('0');
    let title: String = title
        .chars()
        .map(|c| {
            if matches!(c, '/' | ':') || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .take(80)
        .scan(0, |bytes, c| {
            // APFS names are at most 255 UTF-8 bytes; the date and a " 99" suffix need the rest
            *bytes += c.len_utf8();
            (*bytes <= 200).then_some(c)
        })
        .collect();
    let title = title.trim().trim_start_matches('.').trim();
    let title = if title.is_empty() { id } else { title };
    format!("{title} {day} {month}")
}

/// `00:01:02` of a call time.
pub(crate) fn clock(ms: u32) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60
    )
}

/// `transcript.md`: the header, then each line with its time and speaker.
fn transcript_md(header: &str, segments: &[SegmentView]) -> String {
    let esc = |t: &str| escape(t, "\\`*_[]<>#");
    segments.iter().fold(header.to_owned(), |mut out, s| {
        out += &format!(
            "**{} {}:** {}\n\n",
            clock(s.t0_ms.0),
            esc(&speaker_name(&s.speaker.label)),
            esc(&s.text)
        );
        out
    })
}

/// The items an export carries: those its Markdown renders (ready sections in scope, chosen
/// items, never a rejected one).
fn scoped_items(outputs: &CallOutputs, scope: &ShareScope) -> Vec<ItemView> {
    outputs
        .sections
        .iter()
        .filter(|s| scope.sections.is_empty() || scope.sections.contains(&s.kind))
        .filter(|s| s.state == SectionState::Ready)
        .flat_map(|s| s.items.iter())
        .filter(|i| i.review != ReviewState::Rejected)
        .filter(|i| scope.item_ids.is_empty() || scope.item_ids.contains(&i.id))
        .filter(|i| scope.include_unreviewed || i.review != ReviewState::Suggested)
        .cloned()
        .collect()
}

/// `00:01:02,500`.
fn srt_time(ms: u32) -> String {
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

fn srt(segments: &[SegmentView]) -> String {
    segments
        .iter()
        .enumerate()
        .map(|(n, s)| {
            format!(
                "{}\n{} --> {}\n{}: {}\n\n",
                n + 1,
                srt_time(s.t0_ms.0),
                srt_time(s.t1_ms.0),
                speaker_name(&s.speaker.label),
                s.text
            )
        })
        .collect()
}

fn write_payload(
    export: &mut ExportFolder,
    dirs: &[PathBuf],
    payload: ExportPayload,
) -> Result<(), CoreError> {
    let mut write = |dir: usize, name: &str, data: &[u8]| {
        export
            .create_file(dirs[dir].join(name))
            .and_then(|mut file| file.write_all(data))
            .map_err(export_io_error)
    };
    match payload {
        ExportPayload::CallJson { dir, json } => write(dir, "call.json", &json),
        ExportPayload::Markdown {
            dir,
            header,
            outputs,
            scope,
        } => {
            let shared = render(&outputs, &scope, ShareFormat::Markdown)?;
            write(dir, "summary.md", (header + &shared.markdown).as_bytes())
        }
        ExportPayload::Transcript {
            dir,
            header,
            segments,
        } => {
            let json = serde_json::to_string_pretty(&segments).map_err(internal)?;
            for (name, text) in [
                ("transcript.md", transcript_md(&header, &segments)),
                ("transcript.srt", srt(&segments)),
                ("transcript.json", json),
            ] {
                write(dir, name, text.as_bytes())?;
            }
            Ok(())
        }
        ExportPayload::Audio { dir, name, from } => {
            let mut source = File::open(from).map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => audio_unavailable(),
                _ => export_io_error(error),
            })?;
            let mut target = export
                .create_file(dirs[dir].join(name))
                .map_err(export_io_error)?;
            target
                .set_permissions(source.metadata().map_err(export_io_error)?.permissions())
                .map_err(export_io_error)?;
            io::copy(&mut source, &mut target).map_err(export_io_error)?;
            Ok(())
        }
        ExportPayload::Finish => unreachable!("handled by the export writer"),
    }
}

/// `# Title`, then the date and the participants, for the top of an exported Markdown file.
fn markdown_header(
    local: crate::local_time::LocalTime,
    c: &noter_db::rusqlite::Connection,
    id: &str,
) -> noter_db::rusqlite::Result<String> {
    let (title, started_at): (String, i64) = c.query_row(
        "SELECT title, started_at FROM calls WHERE id = ?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut line = vec![local.date(started_at)];
    let mut people = c.prepare(
        "SELECT display_name || CASE WHEN invited_only THEN ' (Invited)' ELSE '' END \
         FROM call_people_labels WHERE call_id = ?1 UNION ALL \
         SELECT display_name || ' (Invited)' FROM unconfirmed_guests WHERE call_id = ?1 ORDER BY 1",
    )?;
    for name in people.query_map([id], |r| r.get::<_, String>(0))? {
        line.push(name?);
    }
    let esc = |t: &str| escape(t, "\\`*_[]<>#");
    let line: Vec<String> = line.iter().map(|t| esc(t)).collect();
    Ok(format!("# {}\n\n{}\n\n", esc(&title), line.join(" · ")))
}

impl Core {
    fn call_facts(&self, id: &str) -> Result<Facts, CoreError> {
        self.store()
            .read(|c| {
                c.query_row(
                    "SELECT title, started_at, audio_deleted, audio_not_stored FROM calls \
                     WHERE id = ?1",
                    [id],
                    |r| {
                        Ok(Facts {
                            title: r.get(0)?,
                            started_at: r.get(1)?,
                            audio_kept: r.get::<_, i64>(2)? == 0 && r.get::<_, i64>(3)? == 0,
                        })
                    },
                )
                .optional()
            })?
            .ok_or_else(not_found)
    }

    /// The call's committed output sections as share reads them: post-call's sections, with the
    /// item sections carrying their `items` rows (their Markdown stands in until there are any).
    fn outputs_for_share(&self, id: &CallId) -> Result<CallOutputs, CoreError> {
        let mut outputs = self.outputs_now(id)?;
        let items = self.items_of_call(id.as_str())?;
        let finished = matches!(
            outputs.status,
            OutputsStatus::Ready | OutputsStatus::PartiallyFailed
        );
        for s in &mut outputs.sections {
            let kind = match s.kind {
                SectionKind::Decisions => ItemKind::Decision,
                SectionKind::ActionItems => ItemKind::ActionItem,
                SectionKind::OpenQuestions => ItemKind::OpenQuestion,
                SectionKind::Risks => ItemKind::Risk,
                _ => continue,
            };
            let mine: Vec<ItemView> = items.iter().filter(|i| i.kind == kind).cloned().collect();
            if !mine.is_empty() {
                s.items = mine;
                s.body_md = None;
                // Items stand for the section's text: they are committed once the outputs are.
                if finished && matches!(s.state, SectionState::Pending | SectionState::Empty) {
                    s.state = SectionState::Ready;
                }
            }
        }
        Ok(outputs)
    }

    // @cpt-flow:cpt-noter-flow-core-items-today-share:p1
    // @cpt-dod:cpt-noter-dod-core-items-today-sharing:p1
    pub(crate) async fn copy_share(&self, args: ShareCopyArgs) -> Result<ShareResult, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-items-today-share:p1:inst-share-request
        self.ready()?;
        let outputs = self.outputs_for_share(&args.call_id)?;
        let shared = render(&outputs, &args.scope, args.format)?;
        // @cpt-end:cpt-noter-flow-core-items-today-share:p1:inst-share-request
        // @cpt-begin:cpt-noter-flow-core-items-today-share:p1:inst-share-copy
        let board = ClipboardText {
            plain: shared.text.clone(),
            markdown: Some(shared.markdown),
            html: Some(shared.html),
        };
        self.deps
            .native_ops
            .clipboard_write(&board)
            .await
            .map_err(|_| {
                CoreError::new(ErrorCode::Internal, "the clipboard did not take the copy")
            })?;
        // @cpt-begin:cpt-noter-algo-core-items-today-format:p1:inst-format-sensitive
        Ok(ShareResult {
            text: shared.text,
            sections: shared.sections,
            items: shared.items,
            unreviewed_in_scope: shared.unreviewed,
            sensitive: outputs.sensitive,
        })
        // @cpt-end:cpt-noter-algo-core-items-today-format:p1:inst-format-sensitive
        // @cpt-end:cpt-noter-flow-core-items-today-share:p1:inst-share-copy
    }

    pub(crate) async fn export_calls(
        &self,
        args: ExportCallsArgs,
    ) -> Result<ExportResult, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-items-today-share:p1:inst-share-request
        self.ready()?;
        let want = &args.include;
        if args.call_ids.is_empty() {
            return Err(invalid("call_ids", ValidationRule::Required));
        }
        if !(want.summary_and_items || want.transcript || want.audio) {
            return Err(invalid("include", ValidationRule::Required));
        }
        // Everything is read before the panel opens: a call that cannot be exported fails first.
        let scope = args.scope.clone().unwrap_or(ShareScope {
            sections: vec![],
            item_ids: vec![],
            include_unreviewed: true,
        });
        let mut calls = Vec::with_capacity(args.call_ids.len());
        let one = args.call_ids.len() == 1;
        let mut suggested = "Noter export".to_owned();
        for id in &args.call_ids {
            let facts = self.call_facts(id.as_str())?;
            let local = self.local_time().wall_ms(facts.started_at);
            let name = folder_name(&facts.title, id.as_str(), local);
            if one {
                suggested.clone_from(&name);
            }
            // @cpt-end:cpt-noter-flow-core-items-today-share:p1:inst-share-request
            // @cpt-begin:cpt-noter-flow-core-items-today-share:p1:inst-share-fail
            if want.audio && !facts.audio_kept {
                return Err(audio_unavailable());
            }
            // A call with nothing to export yet is refused before the panel opens, so no folder
            // is made for it (issue 1053); the render is dropped, the writer renders again.
            if want.summary_and_items {
                render(&self.outputs_for_share(id)?, &scope, ShareFormat::Markdown)?;
            }
            // @cpt-end:cpt-noter-flow-core-items-today-share:p1:inst-share-fail
            // @cpt-begin:cpt-noter-flow-core-items-today-share:p1:inst-share-export
            let mut audio = vec![];
            if args.scope.is_none() && want.audio {
                for track in ["mic", "sys"] {
                    let from = self
                        .audio_dir()
                        .join(id.as_str())
                        .join(format!("{track}.m4a"));
                    if from.is_file() {
                        audio.push((format!("{track}.m4a"), from));
                    }
                }
                if audio.is_empty() {
                    return Err(audio_unavailable());
                }
            }
            calls.push(ExportCall {
                id: id.clone(),
                name,
                markdown: want.summary_and_items,
                transcript: args.scope.is_none() && want.transcript,
                audio,
            });
            // @cpt-end:cpt-noter-flow-core-items-today-share:p1:inst-share-export
        }
        // @cpt-begin:cpt-noter-flow-core-items-today-share:p1:inst-share-panel
        let panel = self
            .deps
            .native_ops
            .save_panel(&suggested, SaveKind::Folder)
            .await;
        let Some(folder) = panel else {
            return Err(CoreError::new(ErrorCode::Cancelled, "export cancelled"));
        };
        // @cpt-end:cpt-noter-flow-core-items-today-share:p1:inst-share-panel
        // @cpt-begin:cpt-noter-flow-core-items-today-share:p1:inst-share-return
        // Bounded queue: only one call's content is rendered and written at a time.
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let names = calls
            .iter()
            .map(|call| call.name.clone())
            .collect::<Vec<_>>();
        let writer = tokio::task::spawn_blocking(move || {
            let mut export = ExportFolder::open(folder, &suggested).map_err(export_io_error)?;
            let dirs = if one {
                vec![export.path.clone()]
            } else {
                names
                    .iter()
                    .map(|name| export.reserve_subfolder(name))
                    .collect::<io::Result<_>>()
                    .map_err(export_io_error)?
            };
            while let Some(payload) = rx.blocking_recv() {
                if matches!(payload, ExportPayload::Finish) {
                    return export.finish().map(Some).map_err(export_io_error);
                }
                write_payload(&mut export, &dirs, payload)?;
            }
            Ok(None)
        });
        let mut failed = None;
        for (dir, call) in calls.into_iter().enumerate() {
            let send = async {
                let stopped = |_| internal("the export writer stopped");
                let outputs = self.outputs_for_share(&call.id)?;
                let (header, transcript) = self.store().read(|c| {
                    let snapshot = c.unchecked_transaction()?;
                    let header = markdown_header(self.local_time(), &snapshot, call.id.as_str())?;
                    let transcript = call
                        .transcript
                        .then(|| segments_of(&snapshot, &call.id, None))
                        .transpose()?;
                    snapshot.commit()?;
                    Ok((header, transcript))
                })?;
                let row = self.call_row(call.id.as_str())?.ok_or_else(not_found)?;
                let items = if call.markdown {
                    scoped_items(&outputs, &scope)
                } else {
                    vec![]
                };
                let mut json = serde_json::json!({ "call": row, "items": items });
                json["call"]["started_at_iso"] = self.local_time().iso(row.started_at.0).into();
                tx.send(ExportPayload::CallJson {
                    dir,
                    json: serde_json::to_vec_pretty(&json).map_err(internal)?,
                })
                .await
                .map_err(stopped)?;
                if call.markdown {
                    tx.send(ExportPayload::Markdown {
                        dir,
                        header: header.clone(),
                        outputs,
                        scope: scope.clone(),
                    })
                    .await
                    .map_err(stopped)?;
                }
                if let Some(segments) = transcript {
                    tx.send(ExportPayload::Transcript {
                        dir,
                        header,
                        segments,
                    })
                    .await
                    .map_err(stopped)?;
                }
                for (name, from) in call.audio {
                    tx.send(ExportPayload::Audio { dir, name, from })
                        .await
                        .map_err(stopped)?;
                }
                Ok::<_, CoreError>(())
            }
            .await;
            if let Err(error) = send {
                failed = Some(error);
                break;
            }
        }
        if failed.is_none() {
            let _ = tx.send(ExportPayload::Finish).await;
        }
        drop(tx);
        match (writer.await.map_err(internal)?, failed) {
            (Ok(Some(result)), None) => Ok(result),
            (Err(error), _) | (_, Some(error)) => Err(error),
            (Ok(None), None) => Err(internal("the export writer stopped")),
        }
        // @cpt-end:cpt-noter-flow-core-items-today-share:p1:inst-share-return
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use noter_protocol::*;

    fn chip(name: &str) -> PersonChip {
        PersonChip {
            id: PersonId::new("per_1"),
            display_name: name.into(),
            short_name: name.into(),
            initials: "A".into(),
            is_you: false,
        }
    }

    fn item(id: &str, text: &str, review: ReviewState) -> ItemView {
        ItemView {
            id: ItemId::new(id),
            rev: Rev(1),
            call: CallRef {
                id: CallId::new("call_1"),
                title: "Planning".into(),
                started_at: TimestampMs(0),
                call_type: CallTypeId("planning".into()),
            },
            kind: ItemKind::ActionItem,
            text: text.into(),
            lang: Lang::En,
            owner: Some(chip("Anna")),
            due: Some(LocalDate("2026-10-16".into())),
            status: ItemStatus::Open,
            review,
            created_by: CreatedBy::Llm,
            topic: None,
            is_engineering: false,
            linked_issue: None,
            spans: vec![TimeSpan {
                call_id: CallId::new("call_1"),
                channel: None,
                t0_ms: OffsetMs(83_000),
                t1_ms: OffsetMs(90_000),
            }],
            handoff: None,
            closed_by: None,
            done_at: None,
            owed: Owed::Other,
            carried_from: None,
            edited: false,
        }
    }

    fn section(kind: SectionKind, state: SectionState) -> OutputSection {
        OutputSection {
            kind,
            state,
            summary_id: None,
            rev: None,
            body_md: None,
            items: vec![],
            reviews: vec![],
            writer: None,
            user_edited: false,
            regenerated_with_edits: false,
            names_updated: false,
            version_count: 1,
            suppressed_count: 0,
        }
    }

    fn outputs(sections: Vec<OutputSection>) -> CallOutputs {
        CallOutputs {
            processing_run: None,
            waiting_for_power: None,
            call_id: CallId::new("call_1"),
            status: OutputsStatus::Ready,
            sections,
            archive: ArchiveStatus::Done,
            review_waiting: 0,
            sensitive: false,
            written_locally: false,
        }
    }

    fn all() -> ShareScope {
        ShareScope {
            sections: vec![],
            item_ids: vec![],
            include_unreviewed: false,
        }
    }

    fn call() -> CallOutputs {
        let mut summary = section(SectionKind::Summary, SectionState::Ready);
        summary.body_md = Some("We **agreed** to ship <script>x</script> & go.".into());
        let mut actions = section(SectionKind::ActionItems, SectionState::Ready);
        actions.items = vec![
            item("itm_1", "Ship *the* importer [now]", ReviewState::Accepted),
            item("itm_2", "Rejected idea", ReviewState::Rejected),
        ];
        outputs(vec![summary, actions])
    }

    #[test]
    fn a_folder_is_named_title_day_month_and_finder_safe() {
        // 2026-01-05 and 2026-12-31 UTC
        let (jan, dec) = (1_767_571_200_000, 1_798_675_200_000);
        assert_eq!(folder_name("Planning", "call_p", jan), "Planning 5 Jan");
        assert_eq!(folder_name("a/b: c", "call_p", dec), "a-b- c 31 Dec");
        assert_eq!(folder_name("  .hidden ", "call_p", jan), "hidden 5 Jan");
        assert_eq!(folder_name(" ", "call_p", jan), "call_p 5 Jan");
        assert_eq!(
            folder_name(&"x".repeat(200), "c", jan).len(),
            80 + " 5 Jan".len()
        );
        // APFS names are at most 255 UTF-8 bytes: a long emoji or Cyrillic title still fits
        let wide = folder_name(&"🎉".repeat(100), "c", jan);
        assert!(
            wide.len() <= 255 && wide.ends_with(" 5 Jan"),
            "{}",
            wide.len()
        );
    }

    #[test]
    fn markdown_has_owner_date_link_and_escapes_markup() {
        let r = render(&call(), &all(), ShareFormat::Markdown).unwrap();
        assert!(r.text.contains("## Action items"), "{}", r.text);
        assert!(
            r.text.contains(r"Ship \*the\* importer \[now\]"),
            "{}",
            r.text
        );
        assert!(r.text.contains("Anna"), "{}", r.text);
        assert!(r.text.contains("2026-10-16"), "{}", r.text);
        // #1053: v1 has no URL scheme (D17), so evidence is a plain call time, never a dead link
        assert!(r.text.contains(" [1:23]"), "{}", r.text);
        assert!(!r.text.contains("noter://"), "{}", r.text);
        assert_eq!((r.sections, r.items, r.unreviewed), (2, 1, 0));
    }

    // #1052: an item closed by evidence is shared as closed, saying why, never as an open to-do
    #[test]
    fn an_item_closed_by_evidence_is_shared_ticked_with_why() {
        let mut closed = item("i", "Rotate the token", ReviewState::Accepted);
        closed.status = ItemStatus::ClosedByEvidence;
        let line = line_of(&closed);
        assert_eq!(line.check, Some(true));
        assert!(
            line.facts.iter().any(|f| f == "closed by evidence"),
            "{:?}",
            line.facts
        );
        let open = line_of(&item("j", "Open one", ReviewState::Accepted));
        assert_eq!(open.check, Some(false));
    }

    #[test]
    fn rejected_items_are_never_included() {
        for f in [ShareFormat::Slack, ShareFormat::Jira, ShareFormat::Markdown] {
            let r = render(&call(), &all(), f).unwrap();
            assert!(!r.text.contains("Rejected idea"), "{f:?}: {}", r.text);
            assert!(!r.html.contains("Rejected idea"));
        }
    }

    #[test]
    fn raw_html_never_reaches_any_form() {
        for f in [ShareFormat::Slack, ShareFormat::Jira, ShareFormat::Markdown] {
            let r = render(&call(), &all(), f).unwrap();
            for out in [&r.text, &r.markdown, &r.html] {
                assert!(!out.contains("<script>"), "{f:?}: {out}");
            }
        }
        let r = render(&call(), &all(), ShareFormat::Markdown).unwrap();
        assert!(r.html.contains("&lt;script&gt;"), "{}", r.html);
        assert!(r.html.contains("<h2>Action items</h2>"), "{}", r.html);
        assert!(r.html.contains("<strong>agreed</strong>"), "{}", r.html);
    }

    #[test]
    fn slack_and_jira_use_their_own_markup() {
        let slack = render(&call(), &all(), ShareFormat::Slack).unwrap().text;
        assert!(slack.contains("*Action items*"), "{slack}");
        assert!(slack.contains("*agreed*"), "{slack}");
        assert!(slack.contains("&lt;script&gt;"), "{slack}");
        assert!(
            slack.contains(" [1:23]") && !slack.contains("noter://"),
            "{slack}"
        );
        assert!(slack.contains("• "), "{slack}");
        let jira = render(&call(), &all(), ShareFormat::Jira).unwrap().text;
        assert!(jira.contains("h2. Action items"), "{jira}");
        // brackets are link markup in Jira: the time goes in parentheses
        assert!(
            jira.contains(" (1:23)") && !jira.contains("noter://"),
            "{jira}"
        );
        assert!(jira.contains(r"\[now\]"), "{jira}");
        assert!(jira.contains("* "), "{jira}");
    }

    #[test]
    fn a_scope_of_sections_renders_only_those() {
        let scope = ShareScope {
            sections: vec![SectionKind::Summary],
            ..all()
        };
        let r = render(&call(), &scope, ShareFormat::Markdown).unwrap();
        assert!(!r.text.contains("Action items"), "{}", r.text);
        assert_eq!((r.sections, r.items), (1, 0));
    }

    #[test]
    fn a_scope_of_items_renders_only_those_items() {
        let mut c = call();
        c.sections[1]
            .items
            .push(item("itm_3", "Second one", ReviewState::Accepted));
        let scope = ShareScope {
            item_ids: vec![ItemId::new("itm_3")],
            ..all()
        };
        let r = render(&c, &scope, ShareFormat::Markdown).unwrap();
        assert!(r.text.contains("Second one") && !r.text.contains("importer"));
        assert_eq!(r.items, 1);
    }

    #[test]
    fn an_item_outside_the_scope_is_invalid_input() {
        let scope = ShareScope {
            sections: vec![SectionKind::Summary],
            item_ids: vec![ItemId::new("itm_1")],
            ..all()
        };
        let e = render(&call(), &scope, ShareFormat::Markdown)
            .err()
            .unwrap();
        assert_eq!(e.code, ErrorCode::InvalidInput);
        let e = render(
            &call(),
            &ShareScope {
                item_ids: vec![ItemId::new("itm_nope")],
                ..all()
            },
            ShareFormat::Markdown,
        )
        .err()
        .unwrap();
        assert_eq!(e.code, ErrorCode::InvalidInput);
    }

    #[test]
    fn unreviewed_items_are_guarded_then_marked() {
        let mut c = call();
        c.sections[1]
            .items
            .push(item("itm_4", "Maybe this", ReviewState::Suggested));
        let e = render(&c, &all(), ShareFormat::Markdown).err().unwrap();
        assert_eq!(e.code, ErrorCode::UnreviewedInScope);
        let scope = ShareScope {
            include_unreviewed: true,
            ..all()
        };
        let r = render(&c, &scope, ShareFormat::Markdown).unwrap();
        assert!(r.text.contains("Not reviewed"), "{}", r.text);
        assert_eq!((r.items, r.unreviewed), (2, 1));
    }

    #[test]
    fn nothing_ready_is_outputs_not_ready() {
        let c = outputs(vec![
            section(SectionKind::Summary, SectionState::Writing),
            section(SectionKind::Decisions, SectionState::Pending),
            section(
                SectionKind::Risks,
                SectionState::Failed {
                    code: ErrorCode::Internal,
                    local_fallback_available: false,
                },
            ),
        ]);
        let e = render(&c, &all(), ShareFormat::Markdown).err().unwrap();
        assert_eq!(e.code, ErrorCode::OutputsNotReady);
    }

    #[test]
    fn a_section_that_is_still_writing_is_left_out_of_a_whole_call_copy() {
        let mut c = call();
        c.sections
            .push(section(SectionKind::Risks, SectionState::Writing));
        let r = render(&c, &all(), ShareFormat::Markdown).unwrap();
        assert_eq!(r.sections, 2);
    }
}
