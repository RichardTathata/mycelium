"""Tests for the outlinks extension. Run: PYTHONPATH=docs/ext python3 -m unittest discover -s docs/ext"""
import os
import tempfile
import unittest

import markdown

import outlinks

BASE = 'https://example.test/blob/main/'


class OutLinksTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        r = self.tmp.name
        for p in ('src/lib.rs', 'examples/README.md', 'examples/microgrid.md',
                  'docs/examples/microgrid.md', 'docs/themes/audit.md'):
            os.makedirs(os.path.dirname(os.path.join(r, p)), exist_ok=True)
            open(os.path.join(r, p), 'w').close()
        self.md = markdown.Markdown(extensions=[outlinks.makeExtension(base_url=BASE, root=r, docs_dir='docs')])

    def tearDown(self):
        self.tmp.cleanup()

    def href(self, link):
        html = self.md.reset().convert(f'[x]({link})')
        start = html.index('href="') + 6
        return html[start:html.index('"', start)]

    def test_a_link_out_of_docs_points_at_github(self):
        self.assertEqual(self.href('../../src/lib.rs'), BASE + 'src/lib.rs')
        self.assertEqual(self.href('../examples/README.md'), BASE + 'examples/README.md')

    def test_the_fragment_is_kept(self):
        self.assertEqual(self.href('../../src/lib.rs#L10'), BASE + 'src/lib.rs#L10')

    def test_a_link_inside_docs_is_left_alone(self):
        # examples/microgrid.md exists at the root too: the page under docs/ wins.
        self.assertEqual(self.href('../examples/microgrid.md'), '../examples/microgrid.md')
        self.assertEqual(self.href('audit.md'), 'audit.md')
        self.assertEqual(self.href('#in-brief'), '#in-brief')

    def test_a_missing_file_is_left_for_the_link_check(self):
        self.assertEqual(self.href('../../src/nosuchfile.rs'), '../../src/nosuchfile.rs')

    def test_absolute_and_escaping_links_are_left_alone(self):
        self.assertEqual(self.href('https://example.org/src/lib.rs'), 'https://example.org/src/lib.rs')
        self.assertEqual(self.href('../../src/../src/lib.rs'), '../../src/../src/lib.rs')


if __name__ == '__main__':
    unittest.main()
