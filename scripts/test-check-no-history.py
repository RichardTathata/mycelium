#!/usr/bin/env python3
"""Mutation checks for scripts/check-no-history.py: each planted line of history on a reader page must fail it, each
allowed form, exempt path, code span and untouched line must pass it, and --all must count without failing.

Every case builds a throwaway git repository (a base commit on `origin/main`, then the planted change, staged unless
the case says otherwise) and runs the script in it, so diff mode is exercised the way `make check` and CI run it.
--list: its cases."""
import os
import subprocess
import sys
import tempfile
from pathlib import Path

# Verification policy rule 3: each case prints `@@case@@ <suite>::<case>` as it starts; --list names them all.
SUITE = 'scripts/test-check-no-history.py'
SCRIPT = Path(__file__).resolve().with_name('check-no-history.py')

# A reader page in each place the lint reads; a planted issue number on each must fail.
IN_SCOPE = {
    'guide': 'docs/guide/planted.md', 'operations': 'docs/operations/planted.md',
    'reference': 'docs/reference/planted.md', 'examples-docs': 'docs/examples/planted.md',
    'themes': 'docs/develop/planted.md', 'brand': 'docs/brand/planted.md', 'journey': 'docs/journey/planted.md', 'docs-top-level': 'docs/philosophy.md',
    'docs-map': 'docs/README.md', 'research-guide': 'docs/publications/research-guide.md',
    'root-readme': 'README.md', 'security-md': 'SECURITY.md', 'contributing': 'CONTRIBUTING.md',
    'agents-md': 'AGENTS.md', 'py-readme': 'mycelium-py/README.md', 'ts-readme': 'mycelium-ts/README.md',
    'wasm-host-readme': 'mycelium-wasm-host/README.md', 'companion-readme': 'mycelium-commitment/README.md',
    'python-companion-readme': 'langgraph-checkpoint-mycelium/README.md',
    'example-readme': 'examples/chat/README.md', 'companion-example-readme': 'mycelium-reason/examples/README.md',
    'templates-readme': 'templates/README.md', 'template-readme': 'templates/governed-call/README.md',
    'deploy-readme': 'deploy/kubernetes/README.md',
}
HTML_SCOPE = {'reference-html': 'docs/reference/planted.html', 'example-html': 'examples/coop/src/bin/planted.html'}
# Not reader pages: the evidence homes, and what the scope names as not a reader page.
EXEMPT = {
    'changelog': 'CHANGELOG.md', 'companion-changelog': 'mycelium-ts/CHANGELOG.md',
    'deprecations-ledger': 'docs/guide/deprecations.md', 'what-is-proven': 'docs/operations/what-is-proven.md',
    'plans': 'docs/plans/planted.md', 'design': 'docs/design/planted.md', 'wiki': 'docs/wiki/dev/.log/planted.md',
    'analysis': 'docs/analysis/planted.md', 'publications-paper': 'docs/publications/planted.md',
    'roadmap': 'ROADMAP.md', 'claude-md': 'CLAUDE.md', 'releasing': 'RELEASING.md',
    'agent-command': '.claude/commands/planted.md', 'test-crate-readme': 'mycelium-model/README.md',
    'generated-catalogue': 'docs/reference/guarantee-catalogue.md', 'library-source': 'src/planted.rs',
}
ROW_FAR = 57  # characters of gap between an id and "plan": one past the 60-character window

CASES = (['clean-page-passes']
         + [f'scope-{k}' for k in IN_SCOPE] + [f'scope-{k}' for k in HTML_SCOPE] + [f'exempt-{k}' for k in EXEMPT]
         + [  # the strict patterns
             'issue-number', 'pr-number', 'issue-word-number', 'pull-request-number', 'issue-url', 'iso-date',
             'nineteen-hundreds-date', 'month-year-date', 'day-month-year-date', 'plan-row-beside-plan-word',
             'plan-row-beside-section-9', 'sr5-beside-row', 'heading-ids-beside-plan-word', 'row-window-inside',
             'row-window-outside', 'review-round', 'seen-failing-first', 'version-stamp', 'probe-fixed-in',
             'since-3-0', 'in-v3-1', 'since-0-2-10', 'available-from-fails', 'security-notice-box-fails',
             'ledger-ref', 'ledger-ref-after-ledger-name', 'ledger-ref-in-ledger-link', 'plan-link', 'wiki-history-link',
             'code-span-plan-path', 'paren-version', 'paren-version-in-ledger-link', 'unreleased-marker',
             'version-subject', 'two-part-with-version-word', 'letter-only-row', 'plan-named-row',
             'two-part-before-it-hung', 'two-part-in-the-gateway', 'two-part-after-a-sentence', 'two-part-in-a-heading',
             'refused-from-two-part', 'table-row-version-stamps', 'plans-id-in-parentheses', 'letter-row-of-a-plans-table',
             'struck-out', 'last-updated-banner',
             # what the strict patterns must not read as history
             'plan-row-without-plan-word', 'non-row-tokens-beside-plan-word', 'k8s-not-a-row',
             'table-rows-not-plan-vocabulary', 'numbering-not-an-issue', 'markdown-heading-anchor', 'code-span',
             'double-backtick-code-span', 'fenced-block', 'tilde-fence', 'html-comment', 'html-script-and-style',
             'date-in-link-target', 'ledger-link-named-upgrade-note', 'section-with-decimals-not-ledger',
             'section-of-another-document-not-ledger', 'dashboard-section-marker', 'external-plans-url',
             'quantity-not-a-version', 'range-not-a-version', 'step-not-a-version', 'licence-not-a-version',
             'quantity-opens-a-clause', 'quantity-in-a-heading', 'refuses-a-version-is-compatibility', 'letter-row-of-the-readers-table',
             'control-ids-in-parentheses', 'tilde-not-struck-out', 'last-updated-in-prose',
             # the escape
             'history-ok-escape', 'history-ok-needs-reason', 'history-ok-short-reason', 'history-ok-not-at-line-end',
             'history-ok-covers-its-line-only',
             # the narrative words: reported, never failing
             'narrative-words-reported', 'is-used-to-not-reported', 'upgrade-section-words-not-reported',
             'upgrade-section-ends', 'upgrade-section-stamps-still-fail',
             # the three allowed version forms
             'compat-requires-version', 'compat-refuses-other-versions', 'compat-requires-block',
             'compat-requirements-table', 'compat-supports-added-in', 'compat-needs-landed-in',
             'compat-refuses-as-of', 'compat-window-bounded', 'since-stamp-never-compatibility',
             'allowed-scheduled-change-box', 'scheduled-box-ends-at-blank-line', 'install-command',
             'release-pin-bump',
             # the feature pages: reported, never failing, until the feature-page contract changes
             'features-reported-not-failing',
             # example sources: only the `//!` header is a reader page
             'example-header-line', 'example-code-line', 'example-header-fence',
             # diff mode against --all
             'diff-ignores-untouched-lines', 'diff-sees-modified-line', 'edited-line-read-whole', 'release-swap-fails', 'diff-sees-committed-and-uncommitted',
             'untracked-ignored-by-default', 'untracked-with-flag', 'rename-within-scope-ignored',
             'rename-into-scope-counts', 'rename-from-features-counts', 'plus-plus-content-line', 'quoted-path-added',
             'quoted-path-modified', 'diff-base-argument', 'all-counts-never-fails', 'all-counts-clean-tree',
             'all-lists-allowances'])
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
    """A repository whose `origin/main` holds `base`; the working tree then gets `head` (staged, or committed with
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
        git(self.root, 'add', '-A')
        if commit:
            git(self.root, 'commit', '-q', '-m', 'head')
        write(self.root, untracked or {})

    def run(self, *args):
        env = {k: v for k, v in os.environ.items() if not k.startswith('GIT_')}
        p = subprocess.run([sys.executable, str(SCRIPT), *args], cwd=self.root, capture_output=True, text=True,
                           env=env)
        return p.returncode, p.stdout + p.stderr

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.tmp.cleanup()


def lint(head, base=None, args=(), **kw):
    with Repo(base=base, head=head, **kw) as repo:
        return repo.run(*args)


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
    assert 'note' in out and f'[{rule}]' in out, f'expected a note [{rule}] in:\n{out}'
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
for key, path in HTML_SCOPE.items():
    case(f'scope-{key}')
    fails('issue-ref', {path: '<html><body>\n<p>The door refuses it (#1060).</p>\n</body></html>\n'})

for key, path in EXEMPT.items():
    case(f'exempt-{key}')
    text = ('//! The door refuses it (#1060), from 2026-12-21, after review round 2.\nfn main() {}\n'
            if path.endswith('.rs') else
            '# Planted\n\nThe door refuses it (#1060) since 2.44.0, from 2026-12-21, after review round 2; '
            'row I3 was seen failing first (§240).\n')
    silent({path: text})

# The strict patterns.
case('issue-number')
fails('issue-ref', page('The bounded retry is tracked as #753.'))
case('pr-number')
fails('issue-ref', page('The second half arrived in PR 2.'))
case('issue-word-number')
fails('issue-ref', page('The bounded retry is tracked in issue 753.'))
case('pull-request-number')
fails('issue-ref', page('It arrived with pull request 1139.'))
case('issue-url')
fails('issue-ref', page('See [the tracking issue](https://github.com/example/mycelium/issues/753).'))
case('iso-date')
fails('date', page('The gateway refuses an unsigned call (from 2026-12-21).'))
case('nineteen-hundreds-date')
fails('date', page('The fixture clock starts at 1999-01-01.'))
case('month-year-date')
fails('date', page('The gateway refuses it, from December 2026.'))
case('day-month-year-date')
fails('date', page('The gateway refuses it, from 21 Dec 2026.'))
case('plan-row-beside-plan-word')
fails('plan-row', page('Cancellation under a mandate, closed by row I4, stops the call.'))
case('plan-row-beside-section-9')
fails('plan-row', page('The bounded cancel answer (§9 O17) is a timeout.'))
case('sr5-beside-row')
fails('plan-row', page('A publisher is bound to its namespaces (row SR5).'))
case('heading-ids-beside-plan-word')
out = fails('plan-row', page('The threat model plan covers H1, H2 and H5.'))
assert "'H1'" in out and "'H2'" in out and "'H5'" in out, out
case('row-window-inside')
fails('plan-row', page('I4 ' + 'a' * (ROW_FAR - 3) + ' plan.'))
case('row-window-outside')
silent(page('I4 ' + 'a' * (ROW_FAR - 2) + ' plan.'))
case('review-round')
fails('review-round', page('A second review round added the counter.'))
case('seen-failing-first')
fails('seen-failing-first', page('The test was seen failing first on the old code.'))
case('version-stamp')
fails('version-stamp', page('Since 2.32 the gateway refuses it.'))
case('probe-fixed-in')
fails('version-stamp', page('Fixed in v2.44.0 (O3).'))
case('since-3-0')
fails('version-stamp', page('Since 3.0 the gateway refuses it.'))
case('in-v3-1')
fails('version-stamp', page('The flag was added in v3.1 for operators.'))
case('since-0-2-10')
fails('version-stamp', page('`call()` takes a deadline since 0.2.10.'))
case('available-from-fails')
fails('version-stamp', {'docs/reference/planted.md': '| Field | Meaning |\n|---|---|\n| `x` | A bound. Available from 2.45 |\n'})
case('security-notice-box-fails')
fails('version-stamp', page('> **Security notice:** versions before 2.44.0 accept an unsigned call; fixed in 2.44.0.'))
case('ledger-ref')
fails('ledger-ref', page('The refusal is §240.'))
case('ledger-ref-after-ledger-name')
fails('ledger-ref', page('The upgrade note is deprecations.md §240.'))
case('ledger-ref-in-ledger-link')
fails('ledger-ref', page('The upgrade note is [§240](deprecations.md#240).'))
case('code-span-plan-path')
fails('plan-link', page('`docs/plans/external-security-review-2026-12-17.md` has the reasons.'))
case('paren-version')
fails('version-stamp', page('The gateway refuses it (2.45.0).'))
case('paren-version-in-ledger-link')
fails('version-stamp', page('The gateway refuses it (2.45.0; [upgrade note](../guide/deprecations.md#249)).'))
case('unreleased-marker')
fails('version-stamp', page('The gateway refuses it (unreleased; [upgrade note](../guide/deprecations.md#249)).'))
case('version-subject')
fails('version-stamp', page('2.45.0 adds batching.'))
case('two-part-with-version-word')
fails('version-stamp', page('From 2.45, the release that signs calls, the gateway refuses an unsigned one.'))
case('letter-only-row')
fails('plan-row', page('The companion boundary is row S.'))
case('plan-named-row')
fails('plan-row', page('The fleet guide is adopter-surface X3 in full.'))
case('two-part-before-it-hung')
fails('version-stamp', page('Before 2.44 it hung.'))
case('two-part-in-the-gateway')
fails('version-stamp', page('- In 2.44 the gateway refuses it.'))
case('two-part-after-a-sentence')
fails('version-stamp', page('The call is signed. Before 3.0, a node trusted it unsigned.'))
case('two-part-in-a-heading')
fails('version-stamp', page('## Changes in 2.44'))
case('refused-from-two-part')
fails('version-stamp', page('Refused from 2.45.'))
case('table-row-version-stamps')  # two real ones, of 2027-01-01
fails('version-stamp', page('| Verb | What it does |', '|---|---|', '| `get` | reads a key (since 0.2.16) |'))
fails('version-stamp', page('| Verb | What it does |', '|---|---|', '| `get` | reads a key (0.2.10) |'))
case('plans-id-in-parentheses')
fails('plan-row', page('The disk cipher (WS2) is a hook.'))
case('letter-row-of-a-plans-table')
fails('plan-row', page('The boundary is row B of the post-360 table.'))
case('struck-out')
fails('struck-out', page('The door ~~accepts~~ refuses it.'))
case('last-updated-banner')
for banner in ('Last updated: spring', '*Last reviewed for the third release*', '> **Last updated** 3.0', 'The door (last verified on a Mac).'):
    fails('updated-banner', page(banner))
case('plan-link')
fails('plan-link', page('The [plan](../plans/identity-and-lifecycle.md) has the reasons.'))
case('wiki-history-link')
fails('plan-link', page('The [delivery ledger](../wiki/dev/history.md) says when.'))

# What the strict patterns must not read as history.
case('plan-row-without-plan-word')
silent(page('A node stores artifacts in S3 or on disk; the I3 digest covers the arguments.'))
case('non-row-tokens-beside-plan-word')
silent(page('Plan the rollout: A2A peers, UTF8 bodies, an EC2 or S3 store, and a review of the log.'))
case('k8s-not-a-row')
silent(page('Plan your K8s rollout.'))
case('table-rows-not-plan-vocabulary')
silent(page('The sheet fills table rows A1 to B2.'))
case('numbering-not-an-issue')
silent(page('Invariants #1 and #2 hold at start-up; step #3 waits.'))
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
case('html-script-and-style')
silent({'examples/planted.html': '<html><head>\n<style>\n/* 2026-12-21 #12 */\n</style>\n<script>\n'
                                 'const since = "since 2.44.0"; // #1060\n</script>\n</head>\n'
                                 '<body><p>A live view of the fleet.</p><code>#12</code></body></html>\n'})
case('date-in-link-target')
silent(page('The [security review](../design/security-review-2026-12-17.md) explains why.'))
case('ledger-link-named-upgrade-note')
silent(page('The [upgrade note](deprecations.md#240) says what to bind first.'))
case('section-with-decimals-not-ledger')
silent(page('HIPAA §164.312(b) maps to the audit log; the status follows RFC 9110 §15.5.',
            'The audit log keeps its §164.312(b) mapping, as §15.5 of the specification asks.'))
case('section-of-another-document-not-ledger')
silent(page('See [audit.md §10](audit.md#10-the-chain), examples/coop/README.md § 13, Paper 1 §12 and [§3](#3-run).'))
case('dashboard-section-marker')
silent({'examples/planted.html': '<html><body>\n<div class="section-marker">§10</div>\n<h2>Flow</h2>\n</body></html>\n'})
case('external-plans-url')
silent(page('The vendor lists its [pricing](https://example.com/plans/pricing).'))
case('quantity-not-a-version')
silent(page('A peer is retried after 2.5 s, and the queue drains in 1.5x the interval.'))
case('range-not-a-version')
silent(page('A weight from 0.5 to 1.0.'))
case('step-not-a-version')
silent(page('Multiply by 1.5 each round; values move in 0.1 steps.'))
case('licence-not-a-version')
silent(page('The figures are licensed CC BY 4.0.'))
case('quantity-opens-a-clause')
silent(page('From 1.5 the curve flattens. In 0.25 the rest is taken. From 2.25 to 3.50 the weight falls.', 'After 2.25 s the call ends.'))
case('quantity-in-a-heading')
silent(page('## A weight from 0.5 to 1.0', '## Migrating from 0.1.x', '## Retried after 2.5 s'))
case('refuses-a-version-is-compatibility')
silent(page('It refuses a node from 2.44. A node refused before 2.44.0 is upgraded first.'))
case('letter-row-of-the-readers-table')
silent(page('In row B of the matrix the node signs.', 'The first row A holds the header.'))
case('control-ids-in-parentheses')
silent(page('Gateway access control (CC6) and the two halves (A1) and (B2).'))
case('tilde-not-struck-out')
silent(page('It takes ~5 s, or ~~ for none, and ~10 s at most.'))
case('last-updated-in-prose')
silent(page('The last updated entry wins. A record is last verified by the reader.', '| Last updated? | Yes |'))

# The escape.
case('history-ok-escape')
out = passes(page('The fixture is pinned to 2026-12-21. <!-- history-ok: the fixture names its own date -->'))
assert 'allowance' in out and 'the fixture names its own date' in out, out
case('history-ok-needs-reason')
fails('date', page('The fixture is pinned to 2026-12-21. <!-- history-ok: x -->'))
case('history-ok-short-reason')
fails('date', page('The fixture is pinned to 2026-12-21. <!-- history-ok: a fixture -->'))  # 9 characters
case('history-ok-not-at-line-end')
fails('date', page('<!-- history-ok: the fixture names its own date --> The fixture is pinned to 2026-12-21.'))
case('history-ok-covers-its-line-only')
fails('date', page('The fixture is pinned. <!-- history-ok: the fixture names its own date -->',
                   'It was pinned on 2026-12-21.'))

# The narrative words: reported, never failing.
case('narrative-words-reported')
for sentence in ('The door used to accept it.', 'It was previously unsigned.', 'The field was renamed.',
                 'It no longer accepts a bare call.', 'Before the fix, it hung.', 'The field was formerly called x.'):
    noted('narrative', page(sentence))
case('is-used-to-not-reported')
silent(page('The key is used to sign the record.'))
UPGRADE = ('## Upgrading from 2.x', '', 'The field is renamed, and a bare call is no longer accepted.', '', '### Renamed routes', '',
           'Two routes are renamed.')
case('upgrade-section-words-not-reported')
silent(page(*UPGRADE))
case('upgrade-section-ends')
out = noted('narrative', page(*UPGRADE, '', '## Use', '', 'It no longer accepts a bare call.'))
assert out.count('[narrative]') == 1, out
case('upgrade-section-stamps-still-fail')
fails('version-stamp', page(*UPGRADE, 'They are refused since 2.44.0.'))

# The three allowed version forms: a compatibility requirement, a Scheduled change box, an install command.
case('compat-requires-version')
silent({'mycelium-ts/README.md': '# SDK\n\nThe loader requires a node from 2.44.0 or later, and pins `eve` 0.80.0.\n'})
case('compat-refuses-other-versions')
silent({'mycelium-ts/README.md': '# SDK\n\nIt refuses a gateway before 2.44.0 and a directory installed beside '
                                 'any other version than 0.80.0.\n'})
case('compat-requires-block')
silent(page('> **Requires:** a node from 2.44.0.', '> A gateway before 2.44.0 is refused.'))
case('compat-requirements-table')
silent(page('| Component | Requirement |', '|---|---|', '| node | from 2.44.0 |', '| SDK | in 0.3.0 or later |'))
case('compat-supports-added-in')
fails('version-stamp', page('The gateway supports batching, added in 2.30.'))
case('compat-needs-landed-in')
fails('version-stamp', page('It needs at least one peer, which landed in 2.41.'))
case('compat-refuses-as-of')
fails('version-stamp', page('The provider refuses it, as of 2.44.0.'))
case('compat-window-bounded')
fails('version-stamp', page('The node supports one listener that the operator names in the unit file and starts '
                            'with the node from 2.44.0 onward'))
case('since-stamp-never-compatibility')
fails('version-stamp', page('The gateway refuses an unsigned call since 2.32.'))
case('allowed-scheduled-change-box')
silent(page('> **Scheduled change (2.46.0):** an unbound publisher is counted in 2.45.0 and refused in 2.46.0.',
            '> Bind each key before upgrading to 2.46.0: [upgrade note](deprecations.md#240).'))
case('scheduled-box-ends-at-blank-line')
fails('version-stamp', page('> **Scheduled change (2.46.0):** refused in 2.46.0.', '', 'Since 2.46.0 it refuses.'))
case('install-command')
silent(page('Get the SDK in 0.3.0 with pip install mycelium-py==0.3.0.'))
case('release-pin-bump')  # an install pin in a code block moves at a release and passes; other release edits do not
PIN = '# Install\n\n```toml\nmycelium = { git = "https://example.invalid/m", tag = "v2.44.0" }\n```\n\n```bash\nTAG=v2.44.0\n```\n'
passes({'docs/guide/planted.md': PIN.replace('2.44.0', '2.45.0')}, base={'docs/guide/planted.md': PIN})

# The feature pages: every rule reported, none failing (the template still asks for plan rows).
case('features-reported-not-failing')
out = noted('issue-ref', {'docs/features/planted.md': '# Planted\n\nClosed by row I4 (#1060) on 2026-12-21, in 2.44.0.\n'})
assert '[plan-row]' in out and '[date]' in out and '[version-stamp]' in out, out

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
case('edited-line-read-whole')  # an edited line is read whole: the author removes the history in the line they touch
fails('issue-ref', {PAGE: BASE[PAGE].replace('An old line', 'An older line')}, base=BASE)
case('release-swap-fails')  # a release removes a stamp from a reader line; it never swaps one in
SWAP = page('The gateway refuses it (unreleased; [upgrade note](../guide/deprecations.md#249)).')
fails('version-stamp', {PAGE: SWAP[PAGE].replace('unreleased', '2.45.0')}, base=SWAP)
case('diff-sees-committed-and-uncommitted')
with Repo(base=BASE, head={PAGE: BASE[PAGE] + 'Committed (#20).\n'}, commit=True) as repo:
    write(repo.root, {'docs/guide/other.md': '# Other\n\nUncommitted, from 2026-12-21.\n'})
    git(repo.root, 'add', 'docs/guide/other.md')
    code, out = repo.run()
    assert code == 1 and 'planted.md:' in out and 'other.md:' in out, out
case('untracked-ignored-by-default')
passes({}, untracked={'docs/operations/new.md': '# New\n\nAdded in #99.\n'})
case('untracked-with-flag')
with Repo(untracked={'docs/operations/new.md': '# New\n\nAdded in #99.\n'}) as repo:
    code, out = repo.run('--include-untracked')
    assert code == 1 and '[issue-ref]' in out, out
case('rename-within-scope-ignored')
with Repo(base=BASE) as repo:
    git(repo.root, 'mv', PAGE, 'docs/guide/moved.md')
    code, out = repo.run()
    assert code == 0, out
case('rename-into-scope-counts')
WIKI = 'docs/wiki/dev/.log/2026-07-05-history.md'
with Repo(base={WIKI: '## [2026-07-05] ingest | x\n\nFixed in #12 on 2026-07-05.\n'}) as repo:
    (repo.root / 'docs/guide').mkdir(parents=True, exist_ok=True)
    git(repo.root, 'mv', WIKI, 'docs/guide/moved.md')
    code, out = repo.run()
    assert code == 1 and 'docs/guide/moved.md' in out and '[issue-ref]' in out, out
case('rename-from-features-counts')
with Repo(base={'docs/features/x.md': '# X\n\nThe limit is row I4 of the plan.\n'}) as repo:
    (repo.root / 'docs/guide').mkdir(parents=True, exist_ok=True)
    git(repo.root, 'mv', 'docs/features/x.md', 'docs/guide/x.md')
    code, out = repo.run()
    assert code == 1 and '[plan-row]' in out, out
case('plus-plus-content-line')  # an added line that starts "++ " is content, not a file header
LINES = [f'Line {i}.' for i in range(1, 13)]
HEAD = list(LINES)
HEAD[2], HEAD[10] = '++ a counter', 'Refused since #12.'
fails('issue-ref', {PAGE: '\n'.join(HEAD) + '\n'}, base={PAGE: '\n'.join(LINES) + '\n'})
case('quoted-path-added')  # git C-quotes a path with a double quote in it
fails('issue-ref', {'docs/guide/we"ird.md': '# Weird\n\nAdded in #12.\n'})
case('quoted-path-modified')
fails('issue-ref', {'docs/guide/we"ird.md': '# Weird\n\nA line.\nAdded in #12.\n'},
      base={'docs/guide/we"ird.md': '# Weird\n\nA line.\n'})
case('diff-base-argument')
with Repo(base=BASE, head={PAGE: BASE[PAGE] + 'Second (#21).\n'}, commit=True) as repo:
    code, out = repo.run('--base', 'HEAD')  # nothing added since HEAD: the committed line is not looked at
    assert code == 0, out
    code, out = repo.run('--base', 'HEAD~1')
    assert code == 1 and '#21' in out and '#12' not in out, out
case('all-counts-never-fails')
code, out = lint({}, base={**BASE, 'docs/operations/x.md': '# X\n\nUsed to fail (#3), 2026-01-01, PR 4.\n',
                           'docs/features/y.md': '# Y\n\nRow I4 of the plan (#5).\n',
                           'CHANGELOG.md': '# Changes\n\n- #1, 2026-01-01.\n'}, args=('--all',))
assert code == 0, out
assert 'docs/guide/planted.md' in out and 'docs/operations/x.md' in out and 'CHANGELOG.md' not in out, out
assert 'docs/features/y.md: 0 strict, 2 held report-only' in out, out
assert 'total: 5 strict, 2 held report-only' in out, out
case('all-counts-clean-tree')
code, out = lint({}, base=page('Present tense only.'), args=('--all',))
assert code == 0 and 'total: 0 strict' in out, out
case('all-lists-allowances')
code, out = lint({}, base=page('Pinned to 2026-12-21. <!-- history-ok: the fixture names its own date -->'),
                 args=('--all',))
assert code == 0 and 'allowance: docs/guide/planted.md:3: the fixture names its own date' in out, out
assert '1 allowance(s)' in out, out

assert sorted(ran) == sorted(CASES), f'cases declared but not run: {sorted(set(CASES) - set(ran))}'
print(f'test-check-no-history: {len(CASES)} cases passed')
