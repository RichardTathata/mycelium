"""A Python-Markdown extension: a relative link that leaves docs/ points at the file on GitHub.

A page may link a repository file the way the repository shows it, `[lib.rs](../../src/lib.rs)` or
`[the README](../../README.md)`. The built site does not contain that file, so the link would ship dead. Zensical has
no hooks or plugins, so the rewrite is a Markdown extension, which both generators load (`markdown_extensions:
- outlinks`, with docs/ext on PYTHONPATH).

Each link is resolved from the page's own directory, exactly as a browser on GitHub resolves it:

- it resolves inside docs/: it is left alone, for the generator to check (a page link, an asset, or a missing file);
- it resolves outside docs/ but inside the repository, to a file or directory that exists: it becomes
  `<base>/<ref>/<path>`, keeping its query and fragment (`blob` for a link, `raw` for an image);
- anything else (outside the repository, or a missing file): it is left alone.

The page's path comes from the generator: MkDocs's `relpath` treeprocessor (its `file.src_uri`) or Zensical's
rendering-context preprocessor (its `page.path`). The `page` setting supplies it directly, for tests. With no page
path, nothing is rewritten.

What it reads: `a[href]` and `img[src]` in the Markdown, and `href`/`src` attributes in raw HTML (`<a href>`,
`<img src>`), with or without a leading `./`. It does not read CSS `url()`, `srcset`, or links built by scripts.

What each generator checks without it: MkDocs's strict build refuses a Markdown link whose target is not a
documentation file; Zensical 0.1.7's strict build refuses a `.md` target outside docs/ but passes any other
target, so `../../src/lib.rs` would ship dead from it. Neither checks raw HTML.

The ref is the environment's `MYCELIUM_DOCS_REF` (CI sets the commit being built), else `main`.
"""
from __future__ import annotations

import os
import posixpath
import re
from urllib.parse import urlsplit

from markdown.extensions import Extension
from markdown.treeprocessors import Treeprocessor

RAW_ATTR = re.compile(r'''(<(?:a|img)\b[^>]*?\s(?:href|src)=)(["'])([^"']*)\2''', re.IGNORECASE)


def page_path(md) -> str | None:
    """The page's path relative to docs/, from whichever generator is rendering."""
    if 'relpath' in md.treeprocessors:  # MkDocs
        f = getattr(md.treeprocessors['relpath'], 'file', None)
        if f is not None:
            return f.src_uri
    for p in md.preprocessors:  # Zensical
        if type(p).__name__ == 'ContextPreprocessor' and getattr(p, 'page', None) is not None:
            return p.page.path
    return None


class OutLinksTreeprocessor(Treeprocessor):
    def __init__(self, md, ext):
        super().__init__(md)
        self.ext = ext

    def target(self, href: str, page: str, kind: str) -> str | None:
        """The GitHub URL for `href` on `page` (docs-relative), or None to leave it alone."""
        parts = urlsplit(href)
        if parts.scheme or parts.netloc or not parts.path or parts.path.startswith('/'):
            return None
        c = self.ext.getConfigs()
        root = os.path.abspath(c['root'])
        docs = c['docs_dir'].strip('/')
        resolved = posixpath.normpath(posixpath.join(docs, posixpath.dirname(page), parts.path))
        if resolved == docs or resolved.startswith(docs + '/') or resolved.startswith('..'):
            return None
        if not os.path.exists(os.path.join(root, resolved)):
            return None
        base = c['raw_url'] if kind == 'img' else c['base_url']
        ref = c['ref'] or os.environ.get('MYCELIUM_DOCS_REF') or 'main'
        url = f"{base.rstrip('/')}/{ref}/{resolved}"
        if parts.query:
            url += '?' + parts.query
        if parts.fragment:
            url += '#' + parts.fragment
        return url

    def run(self, root):
        page = self.ext.getConfig('page') or page_path(self.md)
        if not page:
            return
        for el in root.iter():
            attr = 'href' if el.tag == 'a' else 'src' if el.tag == 'img' else None
            if attr and el.get(attr):
                new = self.target(el.get(attr), page, el.tag)
                if new:
                    el.set(attr, new)
        stash = self.md.htmlStash.rawHtmlBlocks
        for i, block in enumerate(stash):
            if isinstance(block, str):
                stash[i] = RAW_ATTR.sub(lambda m: self.raw(m, page), block)

    def raw(self, m, page: str) -> str:
        kind = 'img' if m.group(1).lower().startswith('<img') else 'a'
        new = self.target(m.group(3), page, kind)
        return m.group(0) if not new else f'{m.group(1)}{m.group(2)}{new}{m.group(2)}'


class OutLinksExtension(Extension):
    def __init__(self, **kwargs):
        self.config = {
            'base_url': ['https://github.com/RichardTathata/mycelium/blob', 'Where a linked repository path points'],
            'raw_url': ['https://raw.githubusercontent.com/RichardTathata/mycelium', 'Where an image path points'],
            'ref': ['', 'The git ref in the URL; empty: MYCELIUM_DOCS_REF, else main'],
            'root': ['.', 'The repository root, relative to the working directory of the build'],
            'docs_dir': ['docs', 'The docs directory, relative to the root'],
            'page': ['', "The page's path relative to docs_dir, for tests; empty: ask the generator"],
        }
        super().__init__(**kwargs)

    def extendMarkdown(self, md):
        # Priority 0, registered before MkDocs's own relpath treeprocessor (also 0): the rewritten links reach its
        # link check as external URLs, and every other treeprocessor has built the links.
        md.treeprocessors.register(OutLinksTreeprocessor(md, self), 'outlinks', 0)


def makeExtension(**kwargs):
    return OutLinksExtension(**kwargs)
