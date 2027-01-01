#!/usr/bin/env python3
"""An example page and a theme page have their template's shape (docs/templates/), and say true things about the run.

An example page is every docs/examples/*.md but the ones in NOT_EXAMPLES. It fails when:
  * the front matter lacks a key, or names a source, scene, theme or pattern that does not exist, a
    capability that docs/examples/capabilities.toml does not have or does not give to this page's programs, or a
    `ci` cell other than the one of its source's row in examples/README.md;
  * a section of the template is missing, extra or out of order;
  * between "In brief" and "Run it" there is no player that names the page's scene, followed by a Mermaid figure with
    accTitle and accDescr;
  * "What this run shows" lacks one of its four paragraphs, or a limitation has no link (or says "none beyond");
  * the walkthrough has no heading, in order, for a step of the scene, or no link that shows it;
  * a fenced block is none of these: a Mermaid figure; quoted code, with its snippet line before it
    (scripts/sync-snippets.py); commands, in a `bash` fence whose every line begins with a command (`COMMANDS`); or
    printed output, with a mark before it that names the CI case which prints it. A `<pre>` is refused;
  * "Run it" has no "You should see", "Where this matters" does not link each theme's hub, or two pages carry one source.
A theme page is every .md but README.md in docs/develop, operate, secure and audit. It fails when a section is missing
or out of order, a limitation has no link, it links no example (its page, or examples/README.md while it has none), or an
example page it links does not name its theme.

scripts/example-pages-baseline.txt lists the failures of pages written before this check. It only shrinks: a mended
line fails until it is taken out, and with --base REF a line that REF does not have fails.

    check-example-pages.py [--root DIR] [--base REF]
    check-example-pages.py --executed LOGS    every printed block is what its case printed in this CI run

The mark is `<!-- output: examples::redistribution_cn -->`, with the case as the job log prints it after `@@case@@`. In the
block `…` stands for what varies within a line, and a line that is only `…` for lines left out. Where no log can show the
block: `<!-- output: not compared: <why> -->`; these are listed at every run.
"""
import json
import re
import subprocess
import sys
import tomllib
from pathlib import Path

BASELINE = 'scripts/example-pages-baseline.txt'
NOT_EXAMPLES = {'docs/examples/reading-the-diagrams.md': 'how to read the diagrams',
                'docs/examples/patterns.md': 'the patterns, with no program around them',
                'docs/examples/README.md': 'an index'}
THEMES = ('develop', 'operate', 'secure', 'audit')
EXAMPLE_SECTIONS = ['In brief', 'Run it', 'What this run shows, and what it does not', 'Walkthrough',
                    'What to try next', 'Where this matters', 'Tested by']
THEME_SECTIONS = ['What it is', 'Why it matters', 'When to use it, and when not', 'How', 'Limitations',
                  'Examples that show this', 'Reference']
REQUIRED = ['source', 'chapter', 'themes', 'capabilities', 'patterns', 'ci']
OPTIONAL = ['scene', 'members', 'spine', 'recorded_from']
NUMERALS = '①②③④⑤⑥⑦⑧⑨'
CODE = {'rust', 'rs', 'python', 'py', 'typescript', 'ts', 'javascript', 'js'}
SNIPPET = re.compile(r'<!-- snippet: \S+#[\w-]+ -->')
# What a line of a command block may begin with, beside `./…` and `NAME=…`. A new command is added here.
COMMANDS = set('cargo cat cd chmod cp curl docker export git grep kill make mkdir mycelium mycelium-artifact mycelium-stem node npm '
               'npx pip python python3 rustup sed sh sha256sum shasum sleep tar'.split())
OUTPUT = re.compile(r'<!-- output: (?:not compared: (?P<why>\S.{9,})|(?P<case>\S+::\S+)) -->')


def front_matter(text):
    """The keys of a page's front matter: a value, or a list in brackets. {} when there is none."""
    m = re.match(r'---\n(.*?)\n---\n', text, re.S)
    out = {}
    for line in m[1].splitlines() if m else []:
        key, _, value = line.partition(':')
        value = value.strip()
        out[key.strip()] = [v.strip() for v in value[1:-1].split(',') if v.strip()] if value.startswith('[') else value.strip('"')
    return out


def sections(text):
    """[(heading, body)] of the second-level sections, fences kept in the bodies."""
    out, fence, body = [], False, None
    for line in re.sub(r'<!--.*?-->', '', text, flags=re.S).splitlines():
        if line.startswith('```'):
            fence = not fence
        if not fence and line.startswith('## '):
            body = []
            out.append((line[3:].strip(), body))
        elif body is not None:
            body.append(line)
    return [(h, '\n'.join(b)) for h, b in out]


def ci_cells(root):
    """{source path: the CI cell} of the matrix in examples/README.md."""
    out = {}
    for line in (root / 'examples/README.md').read_text(encoding='utf-8').splitlines():
        cells = [c.strip() for c in line.strip().strip('|').split('|')]
        if (m := re.search(r'\[src\]\(([^)]+)\)', line)) and len(cells) == 12:
            out[(root / 'examples' / m[1]).resolve().relative_to(root.resolve()).as_posix()] = cells[10]
    return out


def limits(body, fail):
    items = re.findall(r'(?ms)^- \*\*Limitation:\*\*.*?(?=^- |\n\n|\Z)', body)
    if not items and 'none beyond' not in body:
        fail('no "**Limitation:**" item (or "none beyond …")')
    for item in items:
        if '](' not in item:
            fail(f'a limitation links nothing: {" ".join(item.split())[:60]}…')


def fences(text):
    """[(the line before it, its language, its lines)] of every fenced block."""
    out, lines, i = [], text.splitlines(), 0
    while i < len(lines):
        m = re.match(r'\s*(`{3,}|~{3,})\s*([\w+-]*)', lines[i])
        i += 1
        if m:
            start = i
            while i < len(lines) and lines[i].strip() != m[1]:
                i += 1
            out.append((lines[start - 2].strip() if start > 1 else '', m[2].lower(), lines[start:i]))
            i += 1
    return out


def not_commands(lines):
    """The first line of a command block that is no command, or None. A line that ends in `\\` goes on in the next."""
    goes_on = False
    for line in lines:
        words = line.split()
        if words and not goes_on and not (words[0] in COMMANDS or re.match(r'\./\w|[A-Z_]+=', words[0])):
            return line.strip()
        goes_on = line.endswith('\\')
    return None


def printed(text):
    """[(case, why it is not compared, lines)] of a page's printed blocks that carry a mark."""
    return [(m['case'], m['why'], body) for before, lang, body in fences(text) if (m := OUTPUT.fullmatch(before))]


def shows(block, log):
    """The first line of a block that the log does not have where it should, or None. Lines stand together, as printed,
    but for a line that is only `…`."""
    parts, run = [], []
    for line in block:
        if line.strip() == '…':
            parts.append(run)
            run = []
        elif line.strip():
            run.append(line.rstrip())
    parts = [p for p in [*parts, run] if p]
    log = [l.rstrip() for l in log if l.strip()]
    at = 0
    for part in parts:
        want = [re.compile('.+?'.join(re.escape(x) for x in l.split('…'))) for l in part]
        best = 0
        for k in range(at, len(log) - len(want) + 1):
            n = next((j for j, w in enumerate(want) if not w.fullmatch(log[k + j])), len(want))
            best = max(best, n)
            if n == len(want):
                at = k + n
                break
        else:
            return part[min(best, len(part) - 1)]
    return None


def case_logs(directory):
    """{case: the lines printed after its `@@case@@`, in each job that ran it}, without the runner's time stamps and colours."""
    out = {}
    for f in sorted(Path(directory).rglob('*')):
        if not f.is_file():
            continue
        now = None
        for raw in f.read_text(encoding='utf-8', errors='replace').splitlines():
            line = re.sub(r'\x1b\[[0-9;]*[A-Za-z]', '', re.sub(r'^\ufeff?\d{4}-\d\d-\d\dT[\d:.]+Z ?', '', raw))
            if m := re.match(r'@@case@@ (\S+)', line):
                now = []
                out.setdefault(m[1], []).append(now)
            elif line.startswith('##[group]Run '):
                now = None  # the next step; a script's own group is part of what its case prints
            elif now is not None:
                now.append(line)
    return out


def check_executed(root, directory):
    logs, problems, compared, left = case_logs(directory), [], 0, []
    for p in sorted((root / 'docs/examples').glob('*.md')):
        page = p.relative_to(root).as_posix()
        for case, why, block in printed(p.read_text(encoding='utf-8')):
            if why:
                left.append(f'{page}: not compared: {why}')
            elif case not in logs:
                problems.append(f'{page}: no job of this run printed @@case@@ {case}')
            else:
                compared += 1
                missing = [shows(block, log) for log in logs[case]]
                if all(missing):
                    problems.append(f'{page}: {case} did not print, where it should stand: {missing[-1]}')
    return problems, compared, left


def check_example(root, page, text, cells, capabilities):
    problems = []
    fail = problems.append
    fm = front_matter(text)
    for key in REQUIRED:
        if key not in fm:
            fail(f'the front matter has no {key}')
    for key in fm:
        if key not in REQUIRED + OPTIONAL:
            fail(f'the front matter has an unknown key, {key}')
    for path in [fm.get('source', ''), *fm.get('members', [])]:
        if path and not (root / path).exists():
            fail(f'the source {path} does not exist')
    if fm.get('source') and 'ci' in fm and cells.get(fm['source']) != fm['ci']:
        fail(f'ci is {fm["ci"]!r}; the row of {fm["source"]} in examples/README.md says {cells.get(fm["source"])!r}')
    if 'chapter' in fm and not (str(fm['chapter']).isdigit() and 1 <= int(fm['chapter']) <= 10):
        fail('chapter is not 1 to 10')
    for theme in fm.get('themes', []):
        if theme not in THEMES:
            fail(f'theme {theme} is not one of {", ".join(THEMES)}')
    programs = {Path(p).stem for p in [fm.get('source', ''), *fm.get('members', [])]}
    for c in fm.get('capabilities', []):
        if c not in capabilities:
            fail(f'capability {c} is not in docs/examples/capabilities.toml')
        elif not programs & set(capabilities[c].get('examples', [])):
            fail(f'docs/examples/capabilities.toml does not give {c} to {", ".join(sorted(programs))}')
    for c, row in capabilities.items():
        if programs & set(row.get('examples', [])) and c not in fm.get('capabilities', []):
            fail(f'docs/examples/capabilities.toml gives it {c}; the front matter does not name it')
    for p in fm.get('patterns', []):
        if not re.fullmatch(r'P[1-9]\d?', p) or not list((root / 'docs/examples/scenes').glob(f'p{int(p[1:]):02d}-*.scene.jsonl')):
            fail(f'pattern {p} has no scene, docs/examples/scenes/p<nn>-*.scene.jsonl')
    secs = sections(text)
    names = [h for h, _ in secs]
    if names != EXAMPLE_SECTIONS:
        missing = [s for s in EXAMPLE_SECTIONS if s not in names]
        fail(f'the sections are not the template\'s: {"missing " + ", ".join(missing) if missing else "order or extra: " + ", ".join(names)}')
    body = dict(secs)
    for before, lang, lines in fences(text):
        first = (lines or [''])[0].strip()[:60]
        if lang == 'mermaid' or SNIPPET.fullmatch(before) or OUTPUT.fullmatch(before) and lang not in CODE:
            continue
        if lang in CODE:
            fail(f'a {lang} block has no snippet line before it: {first}')
        elif lang != 'bash':
            fail(f'a {lang or "plain"} block has neither an output mark nor a snippet line before it: {first}')
        elif (line := not_commands(lines)) is not None:
            fail(f'a line of a bash block begins with no command this gate knows (COMMANDS): {line[:60]}')
    if re.search(r'<pre\b', text):
        fail('a <pre> block: use a fence, which this gate reads')

    steps = []
    mount = re.search(r'<div class="flow-player"[^>]*?data-flow-scene="([^"]+)"', body.get('In brief', ''), re.S)
    fence = re.search(r'```mermaid\n(.*?)\n```', body.get('In brief', ''), re.S)
    if not mount:
        fail('"In brief" has no player that names a scene')
    else:
        scene = root / 'docs' / mount[1]
        if f'docs/{mount[1]}' != fm.get('scene'):
            fail(f'the player\'s scene is docs/{mount[1]}; the front matter says {fm.get("scene")}')
        if not scene.is_file():
            fail(f'the scene docs/{mount[1]} does not exist')
        else:
            header = json.loads(scene.read_text(encoding='utf-8').splitlines()[0])
            steps = header['steps']
            if header.get('patterns') != fm.get('patterns'):
                fail(f'the scene\'s patterns are {header.get("patterns")}; the front matter says {fm.get("patterns")}')
    if not fence or 'accTitle:' not in fence[1] or 'accDescr:' not in fence[1]:
        fail('"In brief" has no Mermaid figure with accTitle and accDescr')
    elif mount and body['In brief'].index('```mermaid') < mount.start():
        fail('the Mermaid figure comes before the player')
    if 'You should see' not in body.get('Run it', '') and 'you should see' not in body.get('Run it', ''):
        fail('"Run it" does not say what you should see')
    section = body.get(EXAMPLE_SECTIONS[2], '')
    for lead in ('What it asserts.', 'What is a stand-in.', 'What was in force.', 'What it does not exercise.'):
        if f'**{lead}**' not in section:
            fail(f'"{EXAMPLE_SECTIONS[2]}" has no paragraph **{lead}**')
    limits(section, fail)
    walk = body.get('Walkthrough', '')
    heads = re.findall(r'(?m)^### (\S)', walk)
    if steps and heads != list(NUMERALS[:len(steps)]):
        fail(f'the walkthrough\'s headings are {"".join(heads) or "none"}; the scene has {len(steps)} steps, {NUMERALS[:len(steps)]}')
    for s in steps:
        if f'id="step-{s["n"]}"' not in walk or f'data-flow-step="{s["n"]}"' not in walk:
            fail(f'the walkthrough has no link that shows step {s["n"]}')
    for theme in fm.get('themes', []):
        if f'../{theme}/' not in body.get('Where this matters', ''):
            fail(f'"Where this matters" does not link the {theme} hub')
    return problems, fm


def check_theme(page, text, examples):
    problems = []
    theme = page.split('/')[1]
    secs = sections(text)
    if [h for h, _ in secs] != THEME_SECTIONS:
        problems.append(f'the sections are not the template\'s: {", ".join(h for h, _ in secs)}')
    limits(dict(secs).get('Limitations', ''), problems.append)
    linked = re.findall(r'\]\(\.\./examples/([\w-]+\.md)', dict(secs).get('Examples that show this', ''))
    if not linked and 'examples/README.md' not in dict(secs).get('Examples that show this', ''):
        problems.append('it links no example: a page of docs/examples/, or the index where the example has no page yet')
    for e in linked:
        if theme not in examples.get(f'docs/examples/{e}', {}).get('themes', []):
            problems.append(f'it links docs/examples/{e}, which does not name the theme {theme}')
    return problems


def check(root):
    found, examples, carried, cells = [], {}, {}, ci_cells(root)
    capabilities = tomllib.loads((root / 'docs/examples/capabilities.toml').read_text(encoding='utf-8'))['capability']
    for p in sorted((root / 'docs/examples').glob('*.md')):
        page = p.relative_to(root).as_posix()
        if page in NOT_EXAMPLES:
            continue
        problems, fm = check_example(root, page, p.read_text(encoding='utf-8'), cells, capabilities)
        examples[page] = fm
        for src in [fm.get('source', ''), *fm.get('members', [])]:
            if src in carried:
                problems.append(f'{src} is carried by {carried[src]} too')
            carried[src] = page
        found += [f'{page}: {x}' for x in problems]
    for theme in THEMES:
        for p in sorted((root / 'docs' / theme).glob('*.md')):
            if p.name != 'README.md':
                page = p.relative_to(root).as_posix()
                found += [f'{page}: {x}' for x in check_theme(page, p.read_text(encoding='utf-8'), examples)]
    return found, len(examples)


def listed(text):
    return {l for l in text.splitlines() if l and not l.startswith('#')}


def main(argv):
    root = Path(argv[argv.index('--root') + 1]) if '--root' in argv else Path(__file__).resolve().parents[1]
    if '--executed' in argv:
        problems, compared, left = check_executed(root, argv[argv.index('--executed') + 1])
        for x in left + problems:
            print(x)
        print(f'check-example-pages: {compared} printed block(s) compared with this run, {len(left)} not compared, {len(problems)} problem(s)')
        return bool(problems)
    found, n = check(root)
    path = root / BASELINE
    known = listed(path.read_text(encoding='utf-8')) if path.exists() else set()
    bad = sorted(set(found) - known) + [f'{k}  <- mended: take this line out of {BASELINE}' for k in sorted(known - set(found))]
    if '--base' in argv:
        r = subprocess.run(['git', 'show', f'{argv[argv.index("--base") + 1]}:{BASELINE}'], cwd=root, capture_output=True, text=True)
        if r.returncode == 0:  # the change that adds the list has nothing to compare with
            bad += [f'{k}  <- new in {BASELINE}: mend the page instead' for k in sorted(known - listed(r.stdout))]
    for b in bad:
        print(b)
    print(f'check-example-pages: {n} example pages, {len(bad)} problem(s), {len(known)} known')
    return bool(bad)


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
