#!/usr/bin/env python3
"""A reader page carries no history: it says what the library does now (`CLAUDE.md` § Reader pages carry no history).
This file is where the reader-page scope is defined (`kind()`); the rule's other homes point here.

Usage:
  check-no-history.py [--base REF] [--include-untracked]
      Diff mode (the default): read only the lines added or edited since the merge base of HEAD with REF (default
      origin/main), committed, staged or unstaged, and fail on any strict finding. Text a change did not touch cannot
      fail it; an edited line is read whole, so the history already on it fails until it is removed. A file renamed into a reader page from outside the scope (or from a page held to less) counts whole; a
      rename within the scope does not. Untracked files are read only with --include-untracked.
  check-no-history.py --all [-v]
      Full mode: count the findings per file over every tracked reader page, and list each allowance with its reason.
      Never fails. -v lists each finding.

Strict (fails in diff mode): an issue or PR number (`#753`, `PR 2`, `issue 753`, `pull request 9`, a GitHub
issues/pull URL); a date (ISO, or a month with its year); a plan-row id beside plan vocabulary (row, plan, wave,
review, §9; a "table row" is not plan vocabulary), a letter row ("row S", unless the line speaks of a matrix, a header, a
column or the like), a plan's id alone in parentheses (`(WS2)`, by the prefixes in `PLAN_PREFIX`) or a plan named by its file
("adopter-surface X3"); "review round"; "seen failing first"; a version stamp (`since 2.32`, `in v3.1`, `(2.45.0)`,
`(unreleased; …)`, `2.45.0 adds …`; a two-part number with no `v` is a quantity unless "since", "as of", "until" or a version
word is near it, it stands in a heading ("Changes in 2.44"), it opens a clause about what something did ("Before 2.44 it
hung"), or "refused" or "rejected" stands right before it); text struck through; a "Last updated" banner; a ledger ref (a bare 2-3 digit `§240`, or a § in a link to the ledger; a decimal section
or another document's section is not one); a repository link, or a code-span path, into docs/plans/ or the wiki's
history (an external URL never is). On docs/features/ every rule only reports (`REPORT_ONLY_PREFIXES`).
Reported, never failing: history words (used to, previously, formerly, renamed, no longer, before the fix,
superseded, review found), which present-tense alias facts also use. Under a heading about upgrading or migrating, "renamed" and
"no longer" say what the reader must change, and are not reported.

Not history, and kept: present-tense limits (*not built*, a known gap, what an operator must do now).
Never read: code spans (but for a path into the plans), fences, HTML comments, link targets, the script and style of a reader .html, and the
three allowed version forms: a compatibility requirement (a `> **Requires:**` or `> **Compatibility:**` block, a table
whose header names requirements or compatibility, or a version a compatibility word governs in the same clause:
"requires Node.js 18", "refuses a gateway before 2.44.0", "2.44.0 or later"); a `> **Scheduled change (X.Y):**` box;
and an install command (`pip install …`, `cargo install …`, `npm install …`). A line ending
`<!-- history-ok: reason -->` (a reason of at least 12 characters) is allowed, counted and listed by --all; it covers
that line only.

Not caught, for the reviewer: one letter and a number in parentheses with no plan word near ("(P10)", which a page's own list
may use); history inside a code span; a two-part version after a present-tense verb ("it refuses the call in 2.44"), which
reads as a compatibility requirement. Not built here: a rule for dated or versioned heading slugs, and the library rustdoc of src/, mycelium-core/src/ and the companion crates (each crate joins with its own refresh).
"""
from __future__ import annotations

import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

# --- the scope, defined once ---------------------------------------------------------------------------------------
# Not reader pages, each with its reason. Anything matching no SCOPE entry below is out of scope too.
EXEMPT = {
    'CHANGELOG.md': 'what changed in each release, with its upgrade notes and security fixes: history\'s home',
    'ROADMAP.md': 'forward intent, not a description of the library',
    'docs/guide/deprecations.md': 'the deprecations ledger, cited by the binary and the SDKs until it is retired',
    'docs/operations/what-is-proven.md': 'the evidence record: its dates and references scope each claim, and '
                                         'RELEASING.md § 6 re-dates it at every release',
    'docs/reference/guarantee-catalogue.md': 'generated from code; the generator is where a fix goes',
    'docs/reference/rule-catalogue.md': 'generated from code; the generator is where a fix goes',
    'docs/reference/adapter-contract.md': 'generated from code; the generator is where a fix goes',
    'CLAUDE.md': 'the maintainers\' and agents\' on-ramp: it carries the current release by design',
    'RELEASING.md': 'the maintainers\' release procedure',
}
EXEMPT_PREFIXES = {
    'docs/plans/': 'plan rows and their status',
    'docs/design/': 'design records: why a design was chosen',
    'docs/wiki/': 'the maintainers\' and agents\' notebook',
    'docs/analysis/': 'self-audits, dated by nature',
    'docs/publications/': 'papers (all but the research guide, which is in scope)',
    '.claude/': 'agent commands',
    'docs/templates/': 'what an author copies to start a page; scripts/check-example-pages.py holds the pages',
}
EXEMPT_DIRS = {  # top-level directories whose READMEs are not reader pages
    'mycelium-gateway-free-tests': 'a test-only crate', 'mycelium-tls-free-tests': 'a test-only crate',
    'mycelium-model': 'the acceptor model, a CI-only crate', 'loom-spike': 'a concurrency spike',
    'fuzz': 'fuzz targets', 'benches': 'benchmarks', 'docker': 'test images', 'dashboards': 'Grafana JSON',
}
SCOPE_PREFIXES = ('docs/guide/', 'docs/operations/', 'docs/features/', 'docs/reference/', 'docs/examples/',
                  'docs/journey/', 'docs/develop/', 'docs/operate/', 'docs/secure/', 'docs/audit/', 'docs/brand/')
SCOPE_FILES = {'README.md', 'SECURITY.md', 'CONTRIBUTING.md', 'AGENTS.md', 'templates/README.md',
               'docs/publications/research-guide.md'}
COMPANION_READMES = {'langgraph-checkpoint-mycelium', 'strands-session-mycelium'}  # plus every mycelium-*/
# TODO(D10, the feature-page contract PR): docs/features/_template.md still asks a page to name plan rows, so on the
# feature pages every rule is reported, none fails. The contract PR rewrites the template (a limit links a
# what-is-proven anchor) and removes this line.
REPORT_ONLY_PREFIXES = ('docs/features/',)


def kind(path: str) -> str | None:
    """'md' for a Markdown reader page, 'html' for a reader .html, 'rs' for an example source (its `//!` header is
    read), None for anything else."""
    if path in SCOPE_FILES:
        return 'md'
    if path in EXEMPT or path.startswith(tuple(EXEMPT_PREFIXES)) or path.split('/')[0] in EXEMPT_DIRS:
        return None
    parts = path.split('/')
    if path.endswith('.rs'):
        return 'rs' if 'examples' in parts[:-1] else None
    if path.endswith('.html'):
        return 'html' if path.startswith('docs/reference/') or 'examples' in parts[:-1] else None
    if not path.endswith('.md'):
        return None
    if path.startswith(SCOPE_PREFIXES):
        return 'md'
    if len(parts) == 2 and parts[0] == 'docs':
        return 'md'  # the top-level reader pages: philosophy, positioning, threat model, capabilities, the docs map
    if parts[-1] == 'README.md' and (
            'examples' in parts[:-1]
            or (len(parts) == 3 and parts[0] in ('templates', 'deploy'))
            or (len(parts) == 2 and (parts[0].startswith('mycelium-') or parts[0] in COMPANION_READMES))):
        return 'md'
    return None


def report_only(path: str) -> bool:
    return path.startswith(REPORT_ONLY_PREFIXES)


# --- the patterns --------------------------------------------------------------------------------------------------
MONTH = (r'(?:Jan(?:uary)?|Feb(?:ruary)?|Mar(?:ch)?|Apr(?:il)?|May|June?|July?|Aug(?:ust)?|Sep(?:t(?:ember)?)?|'
         r'Oct(?:ober)?|Nov(?:ember)?|Dec(?:ember)?)')
# A numbering, not an issue: "invariants #1 and #2", "step #3".
NUMBERING = re.compile(r'\b(?:invariants?|steps?|items?|rules?|cases?|points?|options?|checks?|questions?|findings?|'
                       r'phases?|tiers?|levels?|no\.)\s+#\d+(?:\s*(?:,|and|or|to|–|-)\s*#\d+)*', re.I)
ISSUE = [re.compile(r'(?<![\w&/#\]])#\d+\b'),
         re.compile(r'\b(?:PRs?|pull requests?|issues?)\s+#?\d+\b', re.I)]
ISSUE_URL = re.compile(r'github\.com/[^\s)]+/(?:issues|pull)/\d+')
DATE = re.compile(r'\b(?:19|20)\d\d-(?:0[1-9]|1[0-2])-(?:0[1-9]|[12]\d|3[01])\b')
MONTH_DATE = re.compile(rf'\b(?:\d{{1,2}}\s+{MONTH}\.?,?\s+|{MONTH}\.?\s+(?:\d{{1,2}},?\s+)?)(?:19|20)\d\d\b')
ROW_ID = re.compile(r'(?<![\w-])[A-Z]{1,3}\d{1,2}[a-d]?(?:-[A-Z])?(?![\w-])')
NOT_ROWS = {'UTF8', 'UTF16', 'SHA1', 'SHA2', 'SHA3', 'MD5', 'EC2', 'S3', 'TLS12', 'TLS13', 'L1', 'L2'}
PLAN_WORD = re.compile(r'(?<!table )\b(?:rows?|plans?|waves?|reviews?)\b|§\s*9(?!\d)', re.I)
ROW_WINDOW = 60  # characters either side of the id
PLAN_NAME = re.compile(r'\b[a-z][a-z0-9]*(?:-[a-z0-9]+)+\s+$')  # a plan named by its file: "adopter-surface X3"
LETTER_ROW = re.compile(r'(?<![Tt]able )\b[Rr]ows?\s+[A-Z]{1,2}(?![\w-])')  # a letter-only row: "row S"
# The reader's own table, not a plan's: "in row B of the matrix". Plan vocabulary beside the word "row" outweighs it.
TABLE_WORD = re.compile(r'\b(?:matrix|tables?|headers?|columns?|cells?|grid|(?:spread)?sheets?)\b', re.I)
PLAN_BEYOND_ROW = re.compile(r'\b(?:plans?|waves?|post-360)\b|§\s*9(?!\d)', re.I)
# A plan's id alone in parentheses: the prefixes of two letters that the plans number their rows with. CC6 is SOC 2's.
PLAN_PREFIX = re.compile(r'\((?:AE|CN|CR|ER|RA|RG|PQ|SR|WS)\d{1,2}[a-d]?\)')
STRUCK = re.compile(r'(?<!~)~~(?=[^\s~]).*?[^\s~]~~(?!~)')
# The banner begins the line or a parenthesis, and names a date, a release or nothing; "the last updated entry wins" does not.
UPDATED = re.compile(r'(?:^[\s>*_|#-]*|\()(?:(?:this )?(?:page|document) )?last[ -](?:updated|reviewed|revised|modified|verified)\b'
                     r'(?=[\s*_]*(?::|$|on\b|in\b|for\b|at\b|v?\d))', re.I)
REVIEW_ROUND = re.compile(r'\breview rounds?\b', re.I)
FAILING_FIRST = re.compile(r'\bseen (?:failing|to fail|fail) first\b', re.I)
NARRATIVE = re.compile(r'\b(?:used to|previously|formerly|renamed|no longer|before the fix|superseded|review found)\b',
                       re.I)
USED_TO_PRESENT = re.compile(r'\b(?:is|are|be|been|being|get|gets|got|can be|may be)\s+$', re.I)
# A version stamp: a preposition and a version, any major. A quantity is not a version: "in 1.5 s", "after 2.5x".
VERSION = re.compile(r'\b(since|from|in|as of|until|before|after|by)\s+(v?)(\d+\.\d+(\.\d+)?)\b(?!\.\d)', re.I)
# A two-part number with no `v` is a quantity ("from 0.5 to 1.0", "by 1.5", "in 0.1 steps") unless a temporal
# preposition (since, as of, until) or a version word near it says it is a version.
TEMPORAL = {'since', 'as of', 'until'}
VERSION_WORD = re.compile(r'\b(?:versions?|releases?|released|tags?|mycelium|minor|major|patch|available|added|'
                          r'landed|introduced|fixed|shipped|changed|removed|deprecated|arrived|refused|accepted)\b', re.I)
VERSION_WORD_WINDOW = 30
# Two more places where a two-part number is a version: a heading, and the opening of a clause that goes on to say what something
# does. There the verb decides ("From 1.5 the curve flattens" is a quantity), or a minor of two digits after a major of at least 1.
RANGE = re.compile(r'^\s*(?:to|and|[-–])\s*v?\d|^\.x', re.I)
CLAUSE_OPENS = re.compile(r'(?:^[\s>*_|#-]*|[.;:,(|—]\s*[*_]*)$')
SUBJECT = re.compile(r'^[*_]*,?\s+(?:the|an?|it|its|they|this|that|these|every|each|no|any|all|you|nodes?|gateways?|clients?)\b', re.I)
BEHAVIOUR = re.compile(r'\b(?:refuse[sd]?|accept(?:s|ed)?|reject(?:s|ed)?|answer(?:s|ed)?|fail(?:s|ed)?|hangs?|hung|require[sd]?|'
                       r'return(?:s|ed)?|sign(?:s|ed)?|trust(?:s|ed)?|(?:was|were|is|are) (?:refused|accepted|signed|trusted|ignored))\b', re.I)
# "Refused from 2.45": the word says what happens from that version on, with no version's holder between them.
REFUSED_FROM = re.compile(r'\b(?:refused|rejected)\s+$', re.I)
# C: a version in parentheses, "(2.45.0)" or "(2.45.0; …)"; the release marker "unreleased"; a version that is the
# subject of a change ("2.45.0 adds batching").
PAREN_VERSION = re.compile(r'\(\s*v?\d+\.\d+\.\d+\s*[;,)]')
UNRELEASED = re.compile(r'\bunreleased\b', re.I)
VERSION_SUBJECT = re.compile(r'\bv?\d+\.\d+(?:\.\d+)?\s+(?:adds|added|ships|shipped|introduces|introduced|removes|removed|'
                             r'brings|changes|changed|deprecates|deprecated|drops|dropped|fixes|fixed)\b', re.I)
UNIT = re.compile(r'^\s*(?:s|ms|µs|us|ns|seconds?|secs?|minutes?|mins?|hours?|h|days?|%|x|×|[kKMGT]i?B|bytes?|'
                  r'GHz|MHz|percent|times|ratio)\b|^%|^×', re.I)
# A compatibility statement: the version a component requires, pins or refuses. The word governs the version in the
# same clause: punctuation or a narrative marker between them breaks it ("supports batching, added in 2.30"), and a
# "since" or "as of" stamp is never one.
COMPAT_BEFORE = re.compile(r'\b(?:requires?|required|needs?|refuses?|refused|rejects?|supports?|supported|compatible|'
                           r'pins?|pinned|minimum|at least|any other version)\b', re.I)
COMPAT_AFTER = re.compile(r'^\s*(?:or|and) (?:later|newer|above)\b', re.I)
CLAUSE_BREAK = re.compile(r'[.;:,()—–!?]|\b(?:added|landed|introduced|fixed|shipped|changed|released|arrived|'
                          r'removed|deprecated|since|as of)\b', re.I)
COMPAT_WINDOW = 50
COMPAT_BLOCK = re.compile(r'^\s{0,3}>\s*\*\*(?:Requires|Compatibility)\b', re.I)
COMPAT_HEADER = re.compile(r'\b(?:requires?|requirements?|compatib\w*|minimum|supported)\b', re.I)
INSTALL = re.compile(r'\b(?:pip3?|uv|cargo|npm|pnpm|yarn|gem|go|brew)\s+(?:install|add|get)\b', re.I)
# B: a ledger ref is a bare 2-3 digit section; not a decimal section (`§164.312(b)`, `RFC 9110 §15.5`), and not a
# section of another document named just before it (`audit.md §10`, `README.md § 13`, `Paper 1 §12`, `HIPAA §164`). A
# § in the text of a link to another page (or to a section of this one) is that page's; in a link to the ledger it
# is a ledger ref. A heading that is only a § marker (a dashboard's own section number) is not one.
LEDGER = re.compile(r'§\s?\d{2,3}\b')
LEDGER_NOT = re.compile(r'[.(]\d|\(')
OTHER_DOCUMENT = re.compile(r'(?<!deprecations)(?:\.(?:md|html|rs|txt|toml|pdf)|\b[A-Z]{2,}(?:\s+[\d.-]+)?|'
                            r'\b[A-Z][a-z]+\s+\d+)\s*$')
EXTERNAL = re.compile(r'^(?:[a-z][a-z0-9+.-]*:|//)', re.I)
SCHEDULED = re.compile(r'^\s{0,3}>\s*\*\*Scheduled change\b', re.I)
HEADING = re.compile(r'^\s{0,3}(#{1,6})\s+(.*)$')
UPGRADE_HEADING = re.compile(r'\b(?:upgrad\w*|migrat\w*)\b', re.I)
UPGRADE_WORDS = {'renamed', 'no longer'}
ALLOW = re.compile(r'<!--\s*history-ok:\s*(\S[^>]{10,}\S)\s*-->\s*$')
FENCE = re.compile(r'^\s{0,3}(`{3,}|~{3,})')
LINK = re.compile(r'(\[[^\]]*\])\(([^)\s]*)(?:\s+"[^"]*")?\)')
COMMENT = re.compile(r'<!--.*?-->')
HTML_SKIP_OPEN = re.compile(r'<(script|style|pre|code)\b', re.I)
TAG = re.compile(r'<[^>]*>')

STRICT = ('issue-ref', 'date', 'plan-row', 'review-round', 'seen-failing-first', 'version-stamp', 'ledger-ref',
          'plan-link', 'struck-out', 'updated-banner')
REPORTED = ('narrative',)


def strip_code_spans(text: str) -> str:
    """Blank each inline code span (a backtick run to the next run of the same length), keeping offsets."""
    out, i = [], 0
    while i < len(text):
        if text[i] != '`':
            out.append(text[i])
            i += 1
            continue
        j = i
        while j < len(text) and text[j] == '`':
            j += 1
        run = text[i:j]
        k = text.find(run, j)
        while k != -1 and (text[k + len(run):k + len(run) + 1] == '`' or (k > 0 and text[k - 1] == '`')):
            k = text.find(run, k + 1)
        if k == -1:
            out.append(run)
            i = j
            continue
        out.append(' ' * (k + len(run) - i))
        i = k + len(run)
    return ''.join(out)


def near(prose: str, m: re.Match) -> str:
    return prose[max(0, m.start() - ROW_WINDOW):m.end() + ROW_WINDOW]


def compatibility(prose: str, m: re.Match) -> bool:
    """Whether the version stamp `m` is a compatibility statement: a compatibility word governs it in its clause."""
    if m.group().lower().startswith(('since', 'as of')):
        return False
    if REFUSED_FROM.search(prose[:m.start()]) and not m.group().lower().startswith('before'):
        return False
    if COMPAT_AFTER.match(prose[m.end():]):
        return True
    before = prose[max(0, m.start() - COMPAT_WINDOW):m.start()]
    breaks = list(CLAUSE_BREAK.finditer(before))
    clause = before[breaks[-1].end():] if breaks else before
    return bool(COMPAT_BEFORE.search(clause))


def opens_behaviour(prose: str, m: re.Match) -> bool:
    """Whether the two-part number in `m` opens a clause that says what something does: "Before 2.44 it hung"."""
    after = prose[m.end():]
    if not CLAUSE_OPENS.search(prose[:m.start()]) or not SUBJECT.match(after):
        return False
    clause = re.split(r'[.;:!?—]', after, maxsplit=1)[0]
    return bool(re.fullmatch(r'[1-9]\d*\.\d{2}', m.group(3)) or BEHAVIOUR.search(clause))


def findings(prose: str, links: list[tuple[str, str]], *, versions_allowed=False, heading=False, upgrading=False, code_paths=()):
    """(rule, matched text) for one line of prose, its link (text, target) pairs already lifted out."""
    found = []
    numbered = NUMBERING.sub(lambda m: ' ' * len(m.group()), prose)
    for pattern in ISSUE:
        found += [('issue-ref', m.group()) for m in pattern.finditer(numbered)]
    found += [('issue-ref', m.group()) for _, target in links for m in ISSUE_URL.finditer(target)]
    found += [('issue-ref', m.group()) for m in ISSUE_URL.finditer(prose)]
    found += [('date', m.group()) for m in DATE.finditer(prose)]
    found += [('date', m.group()) for m in MONTH_DATE.finditer(prose)]
    for m in ROW_ID.finditer(prose):
        if m.group() in NOT_ROWS:
            continue
        if PLAN_WORD.search(near(prose, m)) or PLAN_NAME.search(prose[:m.start()]):
            found.append(('plan-row', m.group()))
    found += [('plan-row', m.group()) for m in LETTER_ROW.finditer(prose)
              if PLAN_BEYOND_ROW.search(near(prose, m)) or not TABLE_WORD.search(near(prose, m))]
    found += [('plan-row', m.group()) for m in PLAN_PREFIX.finditer(prose) if ('plan-row', m.group()[1:-1]) not in found]
    found += [('struck-out', m.group()) for m in STRUCK.finditer(prose)]
    found += [('updated-banner', m.group().strip()) for m in UPDATED.finditer(prose)]
    found += [('review-round', m.group()) for m in REVIEW_ROUND.finditer(prose)]
    found += [('seen-failing-first', m.group()) for m in FAILING_FIRST.finditer(prose)]
    for m in NARRATIVE.finditer(prose):
        if m.group().lower() == 'used to' and USED_TO_PRESENT.search(prose[:m.start()]):
            continue
        if upgrading and m.group().lower() in UPGRADE_WORDS:
            continue
        found.append(('narrative', m.group()))
    if not versions_allowed and not INSTALL.search(prose):
        for m in VERSION.finditer(prose):
            if not m.group(2) and UNIT.match(prose[m.end():]):
                continue
            if not m.group(2) and not m.group(4) and m.group(1).lower() not in TEMPORAL and not VERSION_WORD.search(
                    prose[max(0, m.start() - VERSION_WORD_WINDOW):m.end() + VERSION_WORD_WINDOW]):
                if RANGE.match(prose[m.end():]) or not (heading or opens_behaviour(prose, m)):
                    continue
            if re.search(r'\bCC\s+$', prose[:m.start()]):
                continue  # a licence, CC BY 4.0
            if compatibility(prose, m):
                continue
            found.append(('version-stamp', m.group()))
        found += [('version-stamp', m.group()) for m in PAREN_VERSION.finditer(prose)]
        found += [('version-stamp', m.group()) for m in VERSION_SUBJECT.finditer(prose)]
    found += [('version-stamp', m.group()) for m in UNRELEASED.finditer(prose)]
    for m in LEDGER.finditer(prose):
        if LEDGER_NOT.match(prose[m.end():]) or OTHER_DOCUMENT.search(prose[:m.start()]):
            continue
        found.append(('ledger-ref', m.group()))
    found += [('plan-link', target) for target in [t for _, t in links] + code_paths
              if not EXTERNAL.match(target)
              and (re.search(r'(?:^|/)plans/', target) or 'wiki/dev/history.md' in target)]
    return found


def lift_links(text: str):
    """The text with each link's target blanked (and a § in a link to any page but the ledger), and the pairs."""
    links = []

    def keep(m):
        links.append((m.group(1), m.group(2)))
        label = m.group(1)
        if 'deprecations.md' not in m.group(2):
            label = label.replace('§', ' ')  # another page's section, or this page's
        return label + ' ' * (len(m.group()) - len(label))
    return LINK.sub(keep, text), links


def scan(path: str, text: str):
    """{line number: [(rule, match)]} and {line number: reason} over every reader line of the file."""
    k = kind(path)
    out, allowed = {}, {}
    fence = None
    box = False  # inside a Scheduled-change or Requires/Compatibility blockquote
    in_table = compat_table = False
    html_skip = None
    upgrading = 0  # the level of the heading about upgrading that this line stands under, 0 for none
    for n, raw in enumerate(text.split('\n'), 1):
        line = raw
        if k == 'rs':
            stripped = raw.lstrip()
            if not stripped.startswith('//!'):
                fence, box = None, False
                continue
            line = stripped[3:]
            if line.startswith(' '):
                line = line[1:]
        if k == 'html':
            if html_skip:
                if re.search(rf'</{html_skip}\s*>', line, re.I):
                    html_skip = None
                continue
            opened = HTML_SKIP_OPEN.search(line)
            if opened and not re.search(rf'</{opened.group(1)}\s*>', line[opened.end():], re.I):
                html_skip = opened.group(1)
                line = line[:opened.start()]
            line = re.sub(r'<(script|style|pre|code)\b.*?</\1\s*>', ' ', line, flags=re.I)
        else:
            m = FENCE.match(line)
            if fence:
                rest = line.strip()[len(m.group(1)):].strip() if m else None
                if m and m.group(1)[0] == fence[0] and len(m.group(1)) >= len(fence) and not rest:
                    fence = None
                continue
            if m:
                fence = m.group(1)
                continue
        allow = ALLOW.search(line)
        if allow:
            allowed[n] = allow.group(1)
            continue
        if SCHEDULED.match(line) or COMPAT_BLOCK.match(line):
            box = True
        elif not line.lstrip().startswith('>'):
            box = False
        code_paths = [s for s in re.findall(r'`+([^`]+)`+', line)
                      if 'docs/plans/' in s or 'wiki/dev/history.md' in s]  # the forbidden link, unbracketed
        unlinked = COMMENT.sub(lambda c: ' ' * len(c.group()), strip_code_spans(line))
        if k == 'html':
            unlinked = TAG.sub(lambda t: ' ' * len(t.group()), unlinked)
        stripped = unlinked.strip()
        if stripped.startswith('|'):
            if re.fullmatch(r'\|?[\s:|-]+\|?', stripped):
                continue  # the separator row
            if not in_table:  # the header row: a requirements or compatibility table allows its versions
                compat_table = bool(COMPAT_HEADER.search(stripped))
            in_table = True
        else:
            in_table = compat_table = False
        title = HEADING.match(line) if k != 'html' else None
        if title and (not upgrading or len(title.group(1)) <= upgrading):
            upgrading = len(title.group(1)) if UPGRADE_HEADING.search(title.group(2)) else 0
        prose, links = lift_links(unlinked)
        if k == 'html' and re.fullmatch(r'§\s?\d+', prose.strip()):
            continue  # a dashboard's own section marker
        found = findings(prose, links, versions_allowed=box or compat_table, heading=bool(title),
                         upgrading=bool(upgrading), code_paths=code_paths)
        if found:
            out[n] = found
    return out, allowed


# --- the two modes -------------------------------------------------------------------------------------------------
def git(root: Path, *args: str) -> str:
    p = subprocess.run(['git', '-c', 'core.quotePath=false', *args], cwd=root, capture_output=True, text=True)
    if p.returncode != 0:
        raise RuntimeError(f'git {" ".join(args)}: {p.stderr.strip()}')
    return p.stdout


def line_count(root: Path, path: str) -> int:
    return len((root / path).read_text(encoding='utf-8', errors='replace').split('\n'))


def added_lines(root: Path, base: str, untracked: bool) -> dict[str, set[int]]:
    """Each reader page's line numbers (in the working tree) added since `base`."""
    added: dict[str, set[int]] = {}
    fields = git(root, 'diff', '-M', '--name-status', '-z', base, '--').split('\0')
    i = 0
    while i < len(fields) and fields[i]:
        status = fields[i]
        if status[0] in 'RC':
            old, new, i = fields[i + 1], fields[i + 2], i + 3
        else:
            old = new = fields[i + 1]
            i += 2
        if status[0] == 'D' or not kind(new) or not (root / new).is_file():
            continue
        held_less = not kind(old) or (report_only(old) and not report_only(new))
        if status[0] == 'A' or (status[0] in 'RC' and held_less):
            added[new] = set(range(1, line_count(root, new) + 1))
            continue
        patch = git(root, 'diff', '-M', '--unified=0', '--no-color', '--no-ext-diff', base, '--', old, new)
        in_hunks = False
        for line in patch.split('\n'):
            if line.startswith('@@'):
                in_hunks = True
                m = re.match(r'@@ -\S+ \+(\d+)(?:,(\d+))? @@', line)
                start, count = int(m.group(1)), int(m.group(2) if m.group(2) is not None else 1)
                added.setdefault(new, set()).update(range(start, start + count))
            elif not in_hunks:
                continue  # the file header; after the first hunk a '+++' line is content, never a header
    if untracked:
        for path in git(root, 'ls-files', '-z', '--others', '--exclude-standard').split('\0'):
            if path and kind(path) and (root / path).is_file():
                added[path] = set(range(1, line_count(root, path) + 1))
    return added


def read(root: Path, path: str) -> str:
    return (root / path).read_text(encoding='utf-8', errors='replace')


def diff_mode(root: Path, base_ref: str, untracked: bool) -> int:
    try:
        base = git(root, 'merge-base', 'HEAD', base_ref).strip()
    except RuntimeError as e:
        print(f'check-no-history: no merge base with {base_ref} ({e}); pass --base REF', file=sys.stderr)
        return 2
    strict, notes, allowances, read_lines = [], [], [], 0
    for path, lines in sorted(added_lines(root, base, untracked).items()):
        text = read(root, path)
        found, allowed = scan(path, text)
        source = text.split('\n')
        read_lines += len(lines)
        for n in sorted(lines):
            if n in allowed:
                allowances.append(f'allowance: {path}:{n}: {allowed[n]}')
            for rule, match in found.get(n, []):
                entry = f'{path}:{n}: [{rule}] {match!r} in: {source[n - 1].strip()[:160]}'
                (strict if rule in STRICT and not report_only(path) else notes).append(entry)
    for entry in strict:
        print(entry)
    for entry in notes:
        print(f'note (reported, not failing): {entry}')
    for entry in allowances:
        print(entry)
    if strict:
        print(f'check-no-history: {len(strict)} finding(s) of history on reader pages, in lines added since '
              f'{base[:10]}. A reader page says what the library does now; the evidence goes in the PR body, '
              f'CHANGELOG.md, a design record, the plan or the wiki (CLAUDE.md, reader pages). A justified line '
              f'ends with <!-- history-ok: reason -->.')
        return 1
    print(f'check-no-history: no history added to reader pages ({read_lines} added lines read since {base[:10]}; '
          f'{len(notes)} note(s), {len(allowances)} allowance(s))')
    return 0


def all_mode(root: Path, verbose: bool) -> int:
    totals, files, strict_total, held_total, reported_total = Counter(), 0, 0, 0, 0
    allowances = []
    for path in sorted(p for p in git(root, 'ls-files').split('\n') if p and kind(p)):
        if not (root / path).is_file():
            continue
        files += 1
        found, allowed = scan(path, read(root, path))
        allowances += [f'allowance: {path}:{n}: {reason}' for n, reason in sorted(allowed.items())]
        counts = Counter(rule for entries in found.values() for rule, _ in entries)
        totals.update(counts)
        strict, reported = sum(counts[r] for r in STRICT), sum(counts[r] for r in REPORTED)
        held = 0
        if report_only(path):
            held, strict = strict, 0
        strict_total += strict
        held_total += held
        reported_total += reported
        if strict or held or reported:
            print(f'{path}: {strict} strict, {held} held report-only, {reported} reported')
            if verbose:
                for n, entries in sorted(found.items()):
                    for rule, match in entries:
                        print(f'    {n}: {rule} {match!r}')
    for entry in allowances:
        print(entry)
    by_rule = ', '.join(f'{r} {totals[r]}' for r in STRICT + REPORTED)
    print(f'total: {strict_total} strict, {held_total} held report-only (docs/features/, until the feature-page '
          f'contract changes), {reported_total} reported, over {files} reader files; {len(allowances)} allowance(s); '
          f'matches by rule: {by_rule}')
    return 0


def main(argv: list[str]) -> int:
    root = Path(git(Path.cwd(), 'rev-parse', '--show-toplevel').strip())
    if '--all' in argv:
        return all_mode(root, '-v' in argv or '--verbose' in argv)
    base = 'origin/main'
    if '--base' in argv:
        i = argv.index('--base')
        if i + 1 >= len(argv):
            print('check-no-history: --base needs a ref', file=sys.stderr)
            return 2
        base = argv[i + 1]
    return diff_mode(root, base, '--include-untracked' in argv)


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
