#!/usr/bin/env python3
"""Check live reader routes and resource targets; no network or Rust build needed.

Historical papers/plans and audit ledgers are intentionally outside the claim scan. The link scan is wider: the
philosophy, every page under docs/publications/ (the papers included) and the skills under .claude/commands/ must
link only to files that exist, though their wording is not checked.
This is a structural gate, not a substitute for editorial or accessibility review.
"""
from pathlib import Path
import re
import subprocess
import sys
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parents[1]
ROUTES = {
    'README.md': ['docs/README.md', 'docs/capabilities.md', 'docs/publications/research-guide.md'],
    'docs/README.md': ['capabilities.md', 'publications/customer-pitch.html', 'guide/installation.md', 'operations/README.md', 'publications/research-guide.md'],
    'docs/operations/README.md': ['deployment.md', 'production-readiness.md', '../operate/watching-the-fleet.md', 'diagnostics.md', 'engagement-kit.md'],
    'docs/publications/README.md': ['research-guide.md', 'overclaim-ledger.md'],
}
for deck in ('customer-pitch', 'presentation'):
    ROUTES[f'docs/publications/{deck}.html'] = ['../capabilities.md', '../../examples/README.md', '../operations/what-is-proven.md', '../operations/customer-pilot.md', 'research-guide.md']
CHAPTERS = ['05-skills', '06-tool-discovery', '07-pipelines', '08-a2a-interop', '11-semantic-coordination', '15-reasoning-and-langgraph', '16-guardrails', '17-federation', '18-contracts-and-receipts', '19-replay-and-simulation', '20-authorising-actions', '21-mandates', '22-stability-and-control', '23-knowledge', '24-commitments']
THEME_PAGES = ['sharing-state', 'events-and-scopes', 'service-calls', 'a-fleet-that-grows', 'agreeing']
ROUTES['docs/capabilities.md'] = [f'guide/{chapter}.md' for chapter in CHAPTERS] + [f'develop/{page}.md' for page in THEME_PAGES]
ROUTES['mycelium-wasm-host/README.md'] = ['../docs/guide/tutorials/01-first-stem-fleet.md']
STALE = ['Every action runs under explicit authority and leaves a record you can replay.',
         'Every coordination system before Mycelium', 'always has an up-to-date view, on every node',
         'two published crates', 'loopback (~1 ms overhead)', 'Zero — no processes',
         # A deck links to what-is-proven.md; a dated copy of it on a slide drifts from the page.
         'This slide is the page as of', 'this slide is its summary as of']
# The same rule for any wording: a deck carries no "as of <date>", however phrased or wrapped across source lines.
DATED_COPY = re.compile(r'\bas\s+of\s+\d{4}-\d{2}-\d{2}\b', re.I)
LINK = re.compile(r'\]\(([^\s)]+)(?:\s+"[^"]*")?\)|(?:href|src)=["\']([^"\']+)["\']|^\s*\[[^\]]+\]:\s*(\S+)', re.M)


def links(text):
    text = re.sub(r'```.*?```', '', text, flags=re.S)
    return [next(value for value in match.groups() if value).strip('<>') for match in LINK.finditer(text)]


LIMITS_HEADING = '## What this does not establish'


def companion_readme(path):
    """A companion's README: a crate or package of the workspace that ships to an adopter (adopter-surface X7:
    every one carries its limits under one name)."""
    return (path.endswith('/README.md') and path.count('/') == 1
            and (path.startswith('mycelium-') or path.endswith('-mycelium/README.md')))


def scoped(path):
    return (path in ('README.md', 'docs/README.md', 'docs/capabilities.md', 'docs/positioning.md')
            or path.startswith(('docs/guide/', 'docs/operations/', 'examples/'))
            or (path.startswith('mycelium') and path.endswith('/README.md'))
            or companion_readme(path)
            or path in ('docs/publications/README.md', 'docs/publications/research-guide.md',
                        'docs/publications/customer-pitch.html', 'docs/publications/presentation.html'))


def links_only(path):
    """Checked for missing link targets only: no stale-claim scan, since a paper is a dated record."""
    return (path == 'docs/philosophy.md' or path.startswith(('docs/publications/', '.claude/commands/'))) and not scoped(path)


def check(root):
    errors = []
    names = subprocess.check_output(['git', 'ls-files', '--cached', '--others', '--exclude-standard'], cwd=root, text=True).splitlines()
    files = sorted({p for p in names if (scoped(p) or links_only(p)) and Path(p).suffix in ('.md', '.html')})
    count = 0
    for name in files:
        text = (root / name).read_text()
        urls = links(text)
        for url in urls:
            parsed = urlsplit(url)
            if parsed.scheme or parsed.netloc or not parsed.path or '${' in url:
                continue
            if parsed.path.startswith('/'):
                continue  # HTTP routes in example pages are not repository files.
            count += 1
            target = (root / name).parent / unquote(parsed.path)
            # A skill is read from the repository root, so its links may be written from there.
            from_root = name.startswith('.claude/commands/') and (root / unquote(parsed.path)).exists()
            if not target.exists() and not from_root:
                errors.append(f'{name}: missing resource {url}')
        for phrase in ([] if links_only(name) else STALE):
            if phrase in text:
                errors.append(f'{name}: stale claim: {phrase}')
        # X7: one limits section under one name in every companion README, so the adapter contract's *not carried*
        # cells have one place to cite and a reader finds the limits where the claims are.
        if companion_readme(name) and not re.search(rf'(?m)^{re.escape(LIMITS_HEADING)}\s*$', text):
            errors.append(f'{name}: missing the limits section `{LIMITS_HEADING}` (adopter-surface X7)')
    for name, required in ROUTES.items():
        path = root / name
        if not path.exists():
            errors.append(f'missing reader entry: {name}')
            continue
        urls = links(path.read_text())
        for target in required:
            if target not in urls:
                errors.append(f'{name}: missing reader route {target}')
    for deck in ('customer-pitch', 'presentation'):
        name = f'docs/publications/{deck}.html'
        text = (root / name).read_text()
        for match in DATED_COPY.finditer(text):
            errors.append(f'{name}: dated copy of what-is-proven.md: {" ".join(match.group().split())}')
        for marker in ('aria-label="Previous slide"', 'aria-label="Next slide"', 'aria-live="polite"', 'slide.inert', 'prefers-reduced-motion', '@media print', 'body.reading', "setAttribute('role', 'heading')"):
            if marker not in text:
                errors.append(f'{name}: missing accessibility support: {marker}')
    return errors, len(files), count


if __name__ == '__main__':
    errors, files, count = check(ROOT)
    for error in errors:
        print(error, file=sys.stderr)
    print(f'check-materials: {files} live files, {count} local resources, {len(errors)} failures')
    sys.exit(bool(errors))
