#!/usr/bin/env python3
"""Mutation checks for scripts/check-no-history.py: each planted line of history on a reader page must fail it, each
allowed form, exempt path, code span and untouched line must pass it, and --all must count without failing.

Every case builds a throwaway git repository (a base commit on `origin/main`, then the planted change) and runs the
script in it, so diff mode is exercised the way `make check` and CI run it. --list: its cases."""
import os
import subprocess
import sys
import tempfile
from pathlib import Path

# Verification policy rule 3: each case prints `@@case@@ <suite>::<case>` as it starts; --list names them all.
SUITE = 'scripts/test-check-no-history.py'
SCRIPT = Path(__file__).resolve().with_name('check-no-history.py')

# A reader page in each directory (or file) the lint reads; a planted issue number on each must fail.
IN_SCOPE = {
    'guide': 'docs/guide/planted.md', 'operations': 'docs/operations/planted.md',
    'reference': 'docs/reference/planted.md',
    'examples-docs': 'docs/examples/planted.md', 'themes': 'docs/themes/developer/planted.md',
    'threat-model': 'docs/threat-model.md', 'root-readme': 'README.md', 'py-readme': 'mycelium-py/README.md',
    'ts-readme': 'mycelium-ts/README.md', 'wasm-host-readme': 'mycelium-wasm-host/README.md',
    'example-readme': 'examples/chat/README.md', 'companion-example-readme': 'mycelium-reason/examples/README.md',
}
# The evidence homes: history belongs here, so the lint never reads them.
EXEMPT = {
    'changelog': 'CHANGELOG.md', 'deprecations-ledger': 'docs/guide/deprecations.md', 'plans': 'docs/plans/planted.md',
    'design': 'docs/design/planted.md', 'wiki': 'docs/wiki/dev/.log/planted.md', 'analysis': 'docs/analysis/planted.md',
    'security-notices': 'docs/upgrading/security-notices.md', 'upgrading': 'docs/upgrading/to-3.0.md',
    'publications': 'docs/publications/planted.md', 'roadmap': 'ROADMAP.md',
    'what-is-proven': 'docs/operations/what-is-proven.md', 'generated-catalogue': 'docs/reference/guarantee-catalogue.md', 'library-source': 'src/planted.rs',
}

CASES = (['clean-page-passes']
         + [f'scope-{k}' for k in IN_SCOPE] + [f'exempt-{k}' for k in EXEMPT]
         + [  # the strict patterns
             'issue-number', 'pr-number', 'issue-url', 'iso-date', 'plan-row-beside-plan-word',
             'plan-row-beside-section-9', 'review-round', 'seen-failing-first',
             # what the strict patterns must not read as history
             'plan-row-without-plan-word', 'non-row-tokens-beside-plan-word', 'markdown-heading-anchor',
             'code-span', 'double-backtick-code-span', 'fenced-block', 'tilde-fence', 'html-comment',
             'date-in-link-target', 'history-ok-escape', 'history-ok-needs-reason',
             # the narrative words and the version text: reported, never failing
             'narrative-words-reported', 'is-used-to-not-reported', 'version-stamp-reported',
             'ledger-ref-reported', 'ledger-ref-in-ledger-link', 'plan-link-reported',
             # the three allowed version forms
             'allowed-available-from', 'allowed-scheduled-change-box', 'scheduled-box-ends-at-blank-line',
             'allowed-security-notice', 'compat-requires-version', 'compat-refuses-other-versions',
             'since-stamp-never-compatibility',
             # the feature pages: reported, never failing, until the feature-page contract changes
             'features-reported-not-failing',
             # example sources: only the `//!` header is a reader page
             'example-header-line', 'example-code-line', 'example-header-fence',
             # diff mode against --all
             'diff-ignores-untouched-lines', 'diff-sees-modified-line', 'diff-sees-committed-and-uncommitted',
             'diff-sees-untracked-file', 'diff-ignores-rename', 'diff-base-argument', 'all-counts-never-fails',
             'all-counts-clean-tree'])
if sys.argv[1:] == ['--list']:
    for c in CASES:
        print(f'@@case-list@@ {SUITE}::{c}')
    sys.exit(0)
assert len(CASES) == len(set(CASES)), 'duplicate case name'

ran = []


def case(name):
    assert name in CASES, name
    ran.append(name)
    print(f'@@case@@ {SUITE}::{name}', flush=True)


def git(cwd, *args):
    subprocess.run(['git', *args], cwd=cwd, check=True, capture_output=True, text=True)


def write(root, files):
    for rel, text in files.items():
        path = root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding='utf-8')


class Repo:
    """A repository whose `origin/main` holds `base`; the working tree then gets `head` (uncommitted unless
    `commit`), and `untracked` files that are never added."""

    def __init__(self, base=None, head=None, commit=False, untracked=None):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        git(self.root, 'init', '-q', '-b', 'main')
        git(self.root, 'config', 'user.email', 'test@example.invalid')
        git(self.root, 'config', 'user.name', 'test')
        git(self.root, 'config', 'commit.gpgsign', 'false')
        write(self.root, {'.keep': '', **(base or {})})
        git(self.root, 'add', '-A')
        git(self.root, 'commit', '-q', '-m', 'base')
        git(self.root, 'update-ref', 'refs/remotes/origin/main', 'HEAD')
        git(self.root, 'checkout', '-q', '-b', 'feature')
        write(self.root, head or {})
        if commit:
            git(self.root, 'add', '-A')
            git(self.root, 'commit', '-q', '-m', 'head')
        write(self.root, untracked or {})

    def run(self, *args):
        env = {k: v for k, v in os.environ.items() if not k.startswith('GIT_')}
        p = subprocess.run([sys.executable, str(SCRIPT), *args], cwd=self.root, capture_output=True, text=True,
                           env=env)
        self.tmp_cleanup = None
        return p.returncode, p.stdout + p.stderr


def lint(head, base=None, args=(), **kw):
    repo = Repo(base=base, head=head, **kw)
    try:
        return repo.run(*args)
    finally:
        repo.tmp.cleanup()


def fails(rule, head, base=None, **kw):
    code, out = lint(head, base, **kw)
    assert code == 1, f'expected exit 1 for [{rule}], got {code}:\n{out}'
    assert f'[{rule}]' in out, f'expected [{rule}] in:\n{out}'
    return out


def passes(head, base=None, **kw):
    code, out = lint(head, base, **kw)
    assert code == 0, f'expected exit 0, got {code}:\n{out}'
    return out


def noted(rule, head, base=None, **kw):
    out = passes(head, base, **kw)
    assert f'note' in out and f'[{rule}]' in out, f'expected a note [{rule}] in:\n{out}'
    return out


def silent(head, base=None, **kw):
    """Passes and reports nothing at all: not a failure, not a note."""
    out = passes(head, base, **kw)
    assert '[' not in out, f'expected no finding or note, got:\n{out}'
    return out


PAGE = 'docs/guide/planted.md'


def page(*lines):
    return {PAGE: '# Planted\n\n' + '\n'.join(lines) + '\n'}


case('clean-page-passes')
silent(page('The gateway refuses an unsigned call from a principal with a client certificate on record.'))

for key, path in IN_SCOPE.items():
    case(f'scope-{key}')
    fails('issue-ref', {path: '# Planted\n\nThe door refuses it (#1060).\n'})

for key, path in EXEMPT.items():
    case(f'exempt-{key}')
    text = ('//! The door refuses it (#1060), from 2026-12-21, after review round 2.\nfn main() {}\n'
            if path.endswith('.rs') else
            '# Planted\n\nThe door refuses it (#1060), from 2026-12-21, after review round 2; row I3 was seen failing first.\n')
    silent({path: text})

# The strict patterns.
case('issue-number')
fails('issue-ref', page('The bounded retry is tracked as #753.'))
case('pr-number')
fails('issue-ref', page('The second half arrived in PR 2.'))
case('issue-url')
fails('issue-ref', page('See [the tracking issue](https://github.com/example/mycelium/issues/753).'))
case('iso-date')
fails('iso-date', page('The gateway refuses an unsigned call (from 2026-12-21).'))
case('plan-row-beside-plan-word')
fails('plan-row', page('Cancellation under a mandate, closed by row I4, stops the call.'))
case('plan-row-beside-section-9')
fails('plan-row', page('The bounded cancel answer (§9 O17) is a timeout.'))
case('review-round')
fails('review-round', page('A second review round added the counter.'))
case('seen-failing-first')
fails('seen-failing-first', page('The test was seen failing first on the old code.'))

# What the strict patterns must not read as history.
case('plan-row-without-plan-word')
silent(page('A node stores artifacts in S3 or on disk; the I3 digest covers the arguments.'))
case('non-row-tokens-beside-plan-word')
silent(page('Plan the rollout: A2A peers, UTF8 bodies, an EC2 or S3 store, and a review of the log.'))
case('markdown-heading-anchor')
silent(page('Read [the ledger section](deprecations.md#240) and [this step](#3).'))
case('code-span')
silent(page('The MCP `protocolVersion` is `"2024-11-05"`; the struct `I3` and `#1060` are names here.'))
case('double-backtick-code-span')
silent(page('A span with a backtick inside: ``a ` b 2024-11-05 #12``.'))
case('fenced-block')
silent(page('```toml', 'released = "2026-12-21"  # see #1060, row I3', '```', 'After the block.'))
case('tilde-fence')
silent(page('~~~', 'PR 2 landed 2026-12-21', '~~~'))
case('html-comment')
silent(page('A page. <!-- traced 2026-10-05 for #900 --> It says what is true.'))
case('date-in-link-target')
silent(page('The [security review](../design/security-review-2026-12-17.md) explains why.'))
case('history-ok-escape')
out = passes(page('The fixture is pinned to 2026-12-21. <!-- history-ok: the fixture names its own date -->'))
assert 'allowance' in out and 'the fixture names its own date' in out, out
case('history-ok-needs-reason')
fails('iso-date', page('The fixture is pinned to 2026-12-21. <!-- history-ok: -->'))

# Narrative words and version text: reported, never failing.
case('narrative-words-reported')
for sentence in ('The door used to accept it.', 'It was previously unsigned.', 'The field was renamed.',
                 'It no longer accepts a bare call.', 'Before the fix, it hung.', 'The field was formerly called x.'):
    noted('narrative', page(sentence))
case('is-used-to-not-reported')
silent(page('The key is used to sign the record.'))
case('version-stamp-reported')
noted('version-stamp', page('Since 2.32 the gateway refuses it.'))
case('ledger-ref-reported')
noted('ledger-ref', page('The refusal is §240.'))
case('ledger-ref-in-ledger-link')
silent(page('The upgrade note is [§240](deprecations.md#240).'))
case('plan-link-reported')
noted('plan-link', page('The [plan](../plans/identity-and-lifecycle.md) has the reasons.'))

# The three allowed version forms.
case('allowed-available-from')
silent({'docs/reference/planted.md': '| Field | Meaning |\n|---|---|\n| `x` | A bound. Available from 2.45 |\n'})
case('allowed-scheduled-change-box')
silent(page('> **Scheduled change (2.46.0):** an unbound publisher is counted in 2.45.0 and refused in 2.46.0.',
            '> Bind each key before upgrading to 2.46.0: [upgrade note](deprecations.md#240).'))
case('scheduled-box-ends-at-blank-line')
noted('version-stamp', page('> **Scheduled change (2.46.0):** refused in 2.46.0.', '', 'Since 2.46.0 it refuses.'))
case('allowed-security-notice')
silent(page('> **Security notice:** versions before 2.44.0 accept an unsigned call; fixed in 2.44.0.'))

# Compatibility statements: the version a component requires or refuses is true now, not history.
case('compat-requires-version')
silent({'mycelium-ts/README.md': '# SDK\n\nThe loader requires a node from 2.44.0 or later, and pins `eve` 0.80.0.\n'})
case('compat-refuses-other-versions')
silent({'mycelium-ts/README.md': '# SDK\n\nIt refuses a directory installed beside any other version than 0.80.0, and a '
                                 'gateway before 2.44.0.\n'})

case('since-stamp-never-compatibility')
noted('version-stamp', page('The gateway refuses an unsigned call since 2.32.'))

# The feature pages: every pattern reported, none failing (the template still asks for plan rows).
case('features-reported-not-failing')
out = noted('issue-ref', {'docs/features/planted.md': '# Planted\n\nClosed by row I4 (#1060) on 2026-12-21.\n'})
assert '[plan-row]' in out and '[iso-date]' in out, out

# Example sources: only the `//!` header.
EX = 'examples/planted.rs'
case('example-header-line')
fails('issue-ref', {EX: '//! A fleet that heals (#1060).\nfn main() {}\n'})
case('example-code-line')
passes({EX: '//! A fleet that heals.\n// see #1060, 2026-12-21\nfn main() { let _ = "#1060 2026-12-21"; }\n'})
case('example-header-fence')
passes({EX: '//! A fleet.\n//!\n//! ```text\n//! run on 2026-12-21 (#1060)\n//! ```\nfn main() {}\n'})

# Diff mode against --all.
BASE = page('An old line from 2026-01-02 (#12).')
case('diff-ignores-untouched-lines')
passes({PAGE: BASE[PAGE] + 'A new, present-tense line.\n'}, base=BASE)
case('diff-sees-modified-line')
fails('issue-ref', {PAGE: BASE[PAGE].replace('#12', '#13')}, base=BASE)
case('diff-sees-committed-and-uncommitted')
repo = Repo(base=BASE, head={PAGE: BASE[PAGE] + 'Committed (#20).\n'}, commit=True)
try:
    write(repo.root, {'docs/guide/other.md': '# Other\n\nUncommitted, from 2026-12-21.\n'})
    git(repo.root, 'add', 'docs/guide/other.md')
    code, out = repo.run()
    assert code == 1 and 'planted.md:' in out and 'other.md:' in out, out
finally:
    repo.tmp.cleanup()
case('diff-sees-untracked-file')
fails('issue-ref', {}, untracked={'docs/operations/new.md': '# New\n\nAdded in #99.\n'})
case('diff-ignores-rename')
repo = Repo(base=BASE)
try:
    git(repo.root, 'mv', PAGE, 'docs/guide/moved.md')
    code, out = repo.run()
    assert code == 0, out
finally:
    repo.tmp.cleanup()
case('diff-base-argument')
repo = Repo(base=BASE, head={PAGE: BASE[PAGE] + 'Second (#21).\n'}, commit=True)
try:
    code, out = repo.run('--base', 'HEAD')  # nothing added since HEAD: the committed line is not looked at
    assert code == 0, out
    code, out = repo.run('--base', 'HEAD~1')
    assert code == 1 and '#21' in out and '#12' not in out, out
finally:
    repo.tmp.cleanup()
case('all-counts-never-fails')
code, out = lint({}, base={**BASE, 'docs/operations/x.md': '# X\n\nUsed to fail (#3), 2026-01-01, PR 4.\n',
                           'CHANGELOG.md': '# Changes\n\n- #1, 2026-01-01.\n'}, args=('--all',))
assert code == 0, out
assert 'docs/guide/planted.md' in out and 'docs/operations/x.md' in out and 'CHANGELOG.md' not in out, out
assert 'total' in out.lower(), out
case('all-counts-clean-tree')
code, out = lint({}, base=page('Present tense only.'), args=('--all',))
assert code == 0 and 'total' in out.lower(), out

assert ran == CASES, f'cases declared but not run: {sorted(set(CASES) - set(ran))}'
print(f'test-check-no-history: {len(CASES)} cases passed')
