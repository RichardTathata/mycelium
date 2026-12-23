"""A Python-Markdown extension: a relative link that leaves docs/ points at the file on GitHub.

A page may link a source file the way the repository shows it, `[lib.rs](../../src/lib.rs)`. The built site does not
contain that file, so the link would ship dead: Zensical passes it without a warning, and Zensical has no hooks or
plugins to rewrite it, so the rewrite is a Markdown extension, which both generators load (`markdown_extensions:
- outlinks`, with docs/ext on PYTHONPATH).

A link is rewritten when its path, with every leading `../` removed, names a file or directory at the repository root
and names nothing under docs/: `../../src/lib.rs` becomes `<base_url>src/lib.rs`, and `../examples/microgrid.md` from
docs/themes/ stays a page link because docs/examples/microgrid.md exists. A fragment is kept. Absolute URLs, links
with no `../`, and links that resolve under docs/ are left alone.

The extension sees the Markdown, not the page's path, so a link with too few `../` for its page that happens to name a
repository file is rewritten too; the generator's own link check does not see it.
"""
from __future__ import annotations

import os
import re

from markdown.extensions import Extension
from markdown.treeprocessors import Treeprocessor

UP = re.compile(r'^(?:\.\./)+')


class OutLinksTreeprocessor(Treeprocessor):
    def __init__(self, md, base_url: str, root: str, docs_dir: str):
        super().__init__(md)
        self.base_url = base_url if base_url.endswith('/') else base_url + '/'
        self.root = root
        self.docs_dir = docs_dir

    def target(self, href: str) -> str | None:
        m = UP.match(href)
        if not m:
            return None
        rest = href[m.end():]
        path, sep, frag = rest.partition('#')
        if not path or path.startswith('/') or '..' in path.split('/'):
            return None
        if os.path.exists(os.path.join(self.root, self.docs_dir, path)):
            return None
        if not os.path.exists(os.path.join(self.root, path)):
            return None
        return self.base_url + path + sep + frag

    def run(self, root):
        for a in root.iter('a'):
            new = self.target(a.get('href', ''))
            if new:
                a.set('href', new)


class OutLinksExtension(Extension):
    def __init__(self, **kwargs):
        self.config = {
            'base_url': ['https://github.com/RichardTathata/mycelium/blob/main/', 'Where repository paths point'],
            'root': ['.', 'The repository root, relative to the working directory of the build'],
            'docs_dir': ['docs', 'The docs directory, relative to the root'],
        }
        super().__init__(**kwargs)

    def extendMarkdown(self, md):
        c = self.getConfigs()
        # Priority 0: after every other treeprocessor has built the links.
        md.treeprocessors.register(OutLinksTreeprocessor(md, c['base_url'], c['root'], c['docs_dir']), 'outlinks', 0)


def makeExtension(**kwargs):
    return OutLinksExtension(**kwargs)
