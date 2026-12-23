#!/usr/bin/env python3
"""A reader page carries no history: it says what the library does now (`CLAUDE.md` § Reader pages carry no history).

Usage:
  check-no-history.py [--base REF]   diff mode (the default): read only the lines added since the merge base of HEAD
                                     with REF (default origin/main) — committed, staged, unstaged and untracked — and
                                     fail on any strict finding. It cannot fail a change for text it did not touch.
  check-no-history.py --all [-v]     full mode: count the findings per file over every tracked reader page; never
                                     fails. -v lists each line.

Reader pages: docs/guide (but the deprecations ledger), docs/operations (but what-is-proven.md, the evidence record),
docs/features (reported only, never failing, until the feature-page contract stops asking for plan rows),
docs/reference (but the generated catalogues), docs/examples, docs/themes, docs/threat-model.md, README.md, the SDK and wasm-host READMEs,
every README.md under an examples/ directory, and the `//!` header of every example source. The evidence homes are
never read: CHANGELOG.md, ROADMAP.md, docs/guide/deprecations.md, docs/plans/, docs/design/, docs/wiki/,
docs/analysis/, docs/upgrading/, docs/publications/.

Strict (fails in diff mode): an issue or PR number (`#753`, `PR 2`, a GitHub issues/pull URL), an ISO date, a plan-row
id beside plan vocabulary (row, plan, wave, review, §9), "review round", "seen failing first".
Reported, never failing: history words (used to, previously, formerly, renamed, no longer, before the fix,
superseded, review found), version stamps in prose (`since 2.32`), ledger refs (`§240`) outside a link to the ledger,
links into docs/plans/ or the wiki's history. A version beside a compatibility word (requires, pins, refuses, supports,
at least, any other version) before it, or "or later" after it, is a present-tense statement, not a stamp, and is not reported.

Never history: code spans, fenced blocks, HTML comments, link targets (a date in a file name), and the three allowed
version forms: "Available from 2.x" in a table row, a `> **Scheduled change (2.x):**` box, a `> **Security notice:**`
box. A line ending `<!-- history-ok: reason -->` is allowed and counted.
"""
from __future__ import annotations

import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

EXEMPT_PREFIXES = ('docs/plans/', 'docs/design/', 'docs/wiki/', 'docs/analysis/', 'docs/upgrading/',
                   'docs/publications/')
EXEMPT_FILES = {'CHANGELOG.md', 'ROADMAP.md', 'docs/guide/deprecations.md',
                # the evidence record: its As of header, measurement dates and references scope each claim, and
                # RELEASING.md § 6 re-dates it at every release
                'docs/operations/what-is-proven.md',
                # generated from code; the generator, not the page, is where a fix goes
                'docs/reference/guarantee-catalogue.md', 'docs/reference/rule-catalogue.md',
                'docs/reference/adapter-contract.md'}
SCOPE_PREFIXES = ('docs/guide/', 'docs/operations/', 'docs/features/', 'docs/reference/', 'docs/examples/',
                  'docs/themes/')
SCOPE_FILES = {'README.md', 'docs/threat-model.md', 'mycelium-py/README.md', 'mycelium-ts/README.md',
               'mycelium-wasm-host/README.md'}
# TODO(D10, the feature-page contract PR): docs/features/_template.md still asks a page to name plan rows, so on the
# feature pages every pattern is reported, none fails. The contract PR rewrites the template (a limit links a
# what-is-proven anchor) and removes this line.
REPORT_ONLY_PREFIXES = ('docs/features/',)


def kind(path: str) -> str | None:
    """'md' for a reader page, 'rs' for an example source (its `//!` header is read), None otherwise."""
    if path in EXEMPT_FILES or path.startswith(EXEMPT_PREFIXES):
        return None
    parts = path.split('/')
    if path.endswith('.rs'):
        return 'rs' if 'examples' in parts[:-1] else None
    if not path.endswith('.md'):
        return None
    if path in SCOPE_FILES or path.startswith(SCOPE_PREFIXES):
        return 'md'
    if parts[-1] == 'README.md' and 'examples' in parts[:-1]:
        return 'md'
    return None


# --- the patterns --------------------------------------------------------------------------------------------------
ISSUE = [re.compile(r'(?<![\w&/#\]])#\d+\b'), re.compile(r'\bPRs?\s+#?\d+\b'),
         re.compile(r'github\.com/[^\s)]+/(?:issues|pull)/\d+')]
DATE = re.compile(r'\b(?:19|20)\d\d-(?:0[1-9]|1[0-2])-(?:0[1-9]|[12]\d|3[01])\b')
ROW_ID = re.compile(r'(?<![\w-])[A-Z]{1,3}\d{1,2}[a-z]?(?:-[A-Z])?(?![\w-])')
NOT_ROWS = {'UTF8', 'UTF16', 'SHA1', 'SHA2', 'SHA3', 'MD5', 'EC2', 'S3', 'H1', 'H2', 'H3', 'H4', 'H5', 'H6',
            'TLS12', 'TLS13', 'L1', 'L2'}
PLAN_WORD = re.compile(r'\b(?:rows?|plans?|waves?|reviews?)\b|§\s*9(?!\d)', re.I)
ROW_WINDOW = 60  # characters either side of the id
REVIEW_ROUND = re.compile(r'\breview rounds?\b', re.I)
FAILING_FIRST = re.compile(r'\bseen (?:failing|to fail|fail) first\b', re.I)
NARRATIVE = re.compile(r'\b(?:used to|previously|formerly|renamed|no longer|before the fix|superseded|review found)\b',
                       re.I)
USED_TO_PRESENT = re.compile(r'\b(?:is|are|be|been|being|get|gets|got|can be|may be)\s+$', re.I)
VERSION = re.compile(r'\b(?:since|from|in|as of|until|before|after|by)\s+v?2\.\d+(?:\.\d+)?\b', re.I)
AVAILABLE_FROM = re.compile(r'\bavailable\s+$', re.I)
# a present-tense compatibility statement: the version a component requires, pins or refuses
# a present-tense compatibility statement: the version a component requires, pins or refuses. The word governs the
# version, so it comes before it ("refuses a gateway before 2.44.0") or is "or later" right after it; a "since"
# stamp is always history ("since 2.32 the gateway refuses it").
COMPAT_BEFORE = re.compile(r'\b(?:requires?|required|needs?|refuses?|refused|rejects?|supports?|supported|compatible|'
                           r'pins?|pinned|minimum|at least|any other version)\b', re.I)
COMPAT_AFTER = re.compile(r'^\s*(?:or|and) (?:later|newer|above)\b', re.I)
COMPAT_WINDOW = 50
LEDGER = re.compile(r'§\s?\d{2,3}\b')
BOX = re.compile(r'^\s{0,3}>\s*\*\*(?:Scheduled change\b[^*]*|Security notice)[:*]', re.I)
ALLOW = re.compile(r'<!--\s*history-ok:\s*(\S[^>]*?)\s*-->')
FENCE = re.compile(r'^\s{0,3}(`{3,}|~{3,})')
LINK = re.compile(r'(\[[^\]]*\])\(([^)\s]*)(?:\s+"[^"]*")?\)')
COMMENT = re.compile(r'<!--.*?-->')

STRICT = ('issue-ref', 'iso-date', 'plan-row', 'review-round', 'seen-failing-first')
REPORTED = ('narrative', 'version-stamp', 'ledger-ref', 'plan-link')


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


def findings(prose: str, links: list[tuple[str, str]], *, in_box=False, table_row=False):
    """(rule, matched text) for one segment of prose with its link (text, target) pairs already lifted out."""
    found = []
    for pattern in ISSUE[:2]:
        found += [('issue-ref', m.group()) for m in pattern.finditer(prose)]
    found += [('issue-ref', m.group()) for _, target in links for m in ISSUE[2].finditer(target)]
    found += [('issue-ref', m.group()) for m in ISSUE[2].finditer(prose)]
    found += [('iso-date', m.group()) for m in DATE.finditer(prose)]
    for m in ROW_ID.finditer(prose):
        if m.group() in NOT_ROWS:
            continue
        window = prose[max(0, m.start() - ROW_WINDOW):m.end() + ROW_WINDOW]
        if PLAN_WORD.search(window):
            found.append(('plan-row', m.group()))
    found += [('review-round', m.group()) for m in REVIEW_ROUND.finditer(prose)]
    found += [('seen-failing-first', m.group()) for m in FAILING_FIRST.finditer(prose)]
    for m in NARRATIVE.finditer(prose):
        if m.group().lower() == 'used to' and USED_TO_PRESENT.search(prose[:m.start()]):
            continue
        found.append(('narrative', m.group()))
    if not in_box:
        for m in VERSION.finditer(prose):
            if table_row and m.group().lower().startswith('from') and AVAILABLE_FROM.search(prose[:m.start()]):
                continue
            if not m.group().lower().startswith('since') and (
                    COMPAT_BEFORE.search(prose[max(0, m.start() - COMPAT_WINDOW):m.start()])
                    or COMPAT_AFTER.match(prose[m.end():])):
                continue
            found.append(('version-stamp', m.group()))
    found += [('ledger-ref', m.group()) for m in LEDGER.finditer(prose)]
    found += [('plan-link', target) for _, target in links
              if 'plans/' in target or 'wiki/dev/history.md' in target]
    return found


def lift_links(text: str):
    """The text with each link's target removed (a link into the ledger removed whole), and the (text, target) pairs."""
    links = []

    def keep(m):
        links.append((m.group(1), m.group(2)))
        return ' ' * len(m.group()) if 'deprecations.md' in m.group(2) else m.group(1) + ' ' * (len(m.group()) - len(m.group(1)))
    return LINK.sub(keep, text), links


def scan(path: str, text: str):
    """{line number: [(rule, match)]} and {line number: reason} over every reader line of the file."""
    rs = path.endswith('.rs')
    out, allowed = {}, {}
    fence = None
    box = False
    for n, raw in enumerate(text.split('\n'), 1):
        line = raw
        if rs:
            stripped = raw.lstrip()
            if not stripped.startswith('//!'):
                fence, box = None, False
                continue
            line = stripped[3:]
            if line.startswith(' '):
                line = line[1:]
        m = FENCE.match(line)
        if fence:
            if m and m.group(1)[0] == fence[0] and len(m.group(1)) >= len(fence) and not line.strip()[len(m.group(1)):].strip():
                fence = None
            continue
        if m:
            fence = m.group(1)
            continue
        allow = ALLOW.search(line)
        if allow:
            allowed[n] = allow.group(1)
            continue
        if BOX.match(line):
            box = True
        elif not line.lstrip().startswith('>'):
            box = False
        unlinked = COMMENT.sub(lambda c: ' ' * len(c.group()), strip_code_spans(line))
        table_row = unlinked.lstrip().startswith('|')
        prose, links = lift_links(unlinked)
        found = findings(prose, links, in_box=box, table_row=table_row)
        if found:
            out[n] = found
    return out, allowed


# --- the two modes -------------------------------------------------------------------------------------------------
def git(root: Path, *args: str) -> str:
    p = subprocess.run(['git', '-c', 'core.quotePath=false', *args], cwd=root, capture_output=True, text=True)
    if p.returncode != 0:
        raise RuntimeError(f'git {" ".join(args)}: {p.stderr.strip()}')
    return p.stdout


def added_lines(root: Path, base: str) -> dict[str, set[int]]:
    """Each reader page's line numbers (in the working tree) added since `base`, untracked files whole."""
    added: dict[str, set[int]] = {}
    current = None
    for line in git(root, 'diff', '-M', '--unified=0', '--no-color', '--no-ext-diff', base, '--').split('\n'):
        if line.startswith('+++ '):
            target = line[4:]
            current = target[2:] if target.startswith('b/') else None
        elif line.startswith('@@') and current:
            m = re.match(r'@@ -\S+ \+(\d+)(?:,(\d+))? @@', line)
            start, count = int(m.group(1)), int(m.group(2) or 1)
            added.setdefault(current, set()).update(range(start, start + count))
    for path in git(root, 'ls-files', '--others', '--exclude-standard').split('\n'):
        if path and (root / path).is_file():
            n = len((root / path).read_text(encoding='utf-8', errors='replace').split('\n'))
            added[path] = set(range(1, n + 1))
    return {p: lines for p, lines in added.items() if kind(p)}


def read(root: Path, path: str) -> str:
    return (root / path).read_text(encoding='utf-8', errors='replace')


def diff_mode(root: Path, base_ref: str) -> int:
    try:
        base = git(root, 'merge-base', 'HEAD', base_ref).strip()
    except RuntimeError as e:
        print(f'check-no-history: no merge base with {base_ref} ({e}); pass --base REF', file=sys.stderr)
        return 2
    strict, notes, allowances, read_lines = [], [], [], 0
    for path, lines in sorted(added_lines(root, base).items()):
        if not (root / path).is_file():
            continue
        text = read(root, path)
        found, allowed = scan(path, text)
        source = text.split('\n')
        read_lines += len(lines)
        for n in sorted(lines):
            if n in allowed:
                allowances.append(f'allowance: {path}:{n}: {allowed[n]}')
            for rule, match in found.get(n, []):
                entry = f'{path}:{n}: [{rule}] {match!r} in: {source[n - 1].strip()[:160]}'
                enforced = rule in STRICT and not path.startswith(REPORT_ONLY_PREFIXES)
                (strict if enforced else notes).append(entry)
    for entry in strict:
        print(entry)
    for entry in notes:
        print(f'note (reported, not failing): {entry}')
    for entry in allowances:
        print(entry)
    if strict:
        print(f'check-no-history: {len(strict)} finding(s) of history on reader pages, in lines added since '
              f'{base[:10]}. A reader page says what the library does now; the evidence goes in the PR body, '
              f'CHANGELOG.md, docs/upgrading/, a design record, the plan or the wiki (CLAUDE.md, reader pages). '
              f'A justified line ends with <!-- history-ok: reason -->.')
        return 1
    print(f'check-no-history: no history added to reader pages ({read_lines} added lines read since {base[:10]}; '
          f'{len(notes)} note(s), {len(allowances)} allowance(s))')
    return 0


def all_mode(root: Path, verbose: bool) -> int:
    totals, allowances, files, strict_total, reported_total = Counter(), 0, 0, 0, 0
    for path in sorted(p for p in git(root, 'ls-files').split('\n') if p and kind(p)):
        if not (root / path).is_file():
            continue
        files += 1
        found, allowed = scan(path, read(root, path))
        allowances += len(allowed)
        counts = Counter(rule for entries in found.values() for rule, _ in entries)
        totals.update(counts)
        strict, reported = sum(counts[r] for r in STRICT), sum(counts[r] for r in REPORTED)
        if path.startswith(REPORT_ONLY_PREFIXES):
            strict, reported = 0, strict + reported
        strict_total += strict
        reported_total += reported
        if strict or reported:
            print(f'{path}: {strict} strict, {reported} reported')
            if verbose:
                for n, entries in sorted(found.items()):
                    for rule, match in entries:
                        print(f'    {n}: {rule} {match!r}')
    by_rule = ', '.join(f'{r} {totals[r]}' for r in STRICT + REPORTED)
    print(f'total: {strict_total} strict, {reported_total} reported over {files} reader files '
          f'(docs/features/ reported only until the feature-page contract changes); {allowances} allowance(s); '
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
    return diff_mode(root, base)


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
