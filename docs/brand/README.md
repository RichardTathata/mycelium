# The Mycelium brand

The brand is precise and evidence-first: ink on paper, straight hairlines, a mono display face, and one line that
grows. Everything is engineered except the thread, which branches where something is missing and has no centre,
which is what the library does. Colour carries meaning in the diagrams, so the chrome stays ink on paper.

| File | What it is |
|---|---|
| [`tokens.css`](tokens.css) | Every chrome token as a CSS custom property, light and dark, and the three font stacks |
| [`mark.svg`](mark.svg) | The full mark: ink strokes and the accent tip, following the viewer's system colour scheme |
| [`mark-light.svg`](mark-light.svg) | The full mark in fixed light-scheme colours, for a light ground |
| [`mark-dark.svg`](mark-dark.svg) | The full mark in fixed dark-scheme colours, for a dark ground |
| [`favicon.svg`](favicon.svg) | The 16 px cut: one branch, ink only, following the system colour scheme |

## Type

| Role | Face | Where |
|---|---|---|
| Display | Martian Mono 500; semi-condensed (87.5% width) on narrow screens | The wordmark, page titles and section headings |
| Body | IBM Plex Sans 400, 600 for emphasis | Running text, navigation, captions |
| Code and evidence | IBM Plex Mono 400 / 500 | Code, commands, rule ids, `PASS:` lines, labels |

The display face is mono because the product's evidence is mono: rule ids, `PASS:` lines, receipts and recorded runs,
which the pages quote rather than paraphrase. The body face stays plain so long pages read easily. Display text sets
at weight 500 with tracking `-0.01em`. The wordmark is `mycelium`, lowercase, with the mark at 1.05 em beside it, a
third of an em from the word, and never under 24 px (below that the mark loses its accent tip). The site header sets
a 24 px mark beside an 18 px wordmark, 6 px from the word. Body text is never smaller than 11 px.

On narrow screens the display face sets at its semi-condensed width (`font-stretch: 87.5%`, the
`--brand-display-width` token), so long titles wrap in fewer lines; wider screens use the normal width. The breakpoint
is `max-width: 34.99em`, which is 560 px at the default 16 px font size and moves with a larger user font size. It is
the same family and weight, so the wordmark and headings keep their shape.

The three families are on Google Fonts:

```html
<link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Martian+Mono:wdth,wght@87.5..100,400..600&family=IBM+Plex+Sans:ital,wght@0,400;0,500;0,600;1,400&family=IBM+Plex+Mono:wght@400;500&display=swap">
```

Each stack in `tokens.css` falls back to a system face, so a page without the web fonts still reads.

## Colour

The neutrals lean slightly toward olive (OKLCH hue 116–129°, chroma at most 0.025), so the page reads as one material
rather than a stock grey. Every token is prefixed `--brand-`, and the light set and both dark sets define the same
colour tokens.

| Token | Light | Dark | Use |
|---|---|---|---|
| `paper` | `#f4f5f0` | `#11130f` | Page background |
| `surface` | `#e9ebe3` | `#1a1d17` | Code blocks, hover fills |
| `raised` | `#fafbf7` | `#171a13` | Cards and figures above the paper |
| `line` | `#cdd1c4` | `#2e3329` | Every rule and border |
| `ink` | `#191b16` | `#e3e6dc` | Text, the mark, the hero thread's strokes, primary buttons |
| `muted` | `#53584c` | `#9da394` | Secondary text |
| `link-rule` | `#828778` | `#646a5b` | Link underlines; never text |
| `accent` | `#7f7e3b` | `#9c9c65` | The four uses below; never text |
| `on-ink` | `#f4f5f0` | `#11130f` | Text on an ink fill |
| `focus` | `#7f7e3b` | `#9c9c65` | The 2 px focus ring: the accent |

The thread is a shape, not a colour: its strokes are `ink`, and only its tip takes the accent. Links are ink with a
`link-rule` underline that darkens to ink on hover. Buttons are ink or paper.

### The accent

The accent is olive at OKLCH hue 108°: L 0.58 / C 0.09 in light mode, L 0.68 / C 0.075 in dark. It is a dull khaki,
not a lime, and it is never used for text. It reads apart from ink where the tip continues the ink stroke (4.1:1
against ink in light mode, 2.3:1 in dark), and it is at least 3:1 on every ground it sits on: paper, surface and
raised (the table below). It never sits on `line`.

Against the diagrams' layer colours, it sits 33° from Layer II amber and 40° from Layer III green in light mode, and
28° and about 37° in dark. Its chroma is 0.76× amber's and 0.64× green's in light mode, and 0.53× and 0.41× in dark,
so it never reads as a layer. It has four uses and no others:

1. the mark's growing tip;
2. the hero thread's tip;
3. the current-page marker in the navigation;
4. the focus ring.

### Contrast

WCAG 2 contrast ratios, computed from the hex values above:

| Pair | Light | Dark |
|---|---|---|
| `ink` on `paper` | 15.8:1 | 14.8:1 |
| `ink` on `surface` | 14.4:1 | 13.5:1 |
| `ink` on `raised` | 16.7:1 | 13.9:1 |
| `muted` on `paper` | 6.7:1 | 7.2:1 |
| `muted` on `surface` | 6.1:1 | 6.6:1 |
| `muted` on `raised` | 7.0:1 | 6.8:1 |
| `on-ink` on `ink` | 15.8:1 | 14.8:1 |
| `accent` on `paper` | 3.9:1 | 6.5:1 |
| `accent` on `surface` | 3.5:1 | 6.0:1 |
| `accent` on `raised` | 4.1:1 | 6.2:1 |
| `accent` against `ink` | 4.1:1 | 2.3:1 |
| `link-rule` on `paper` | 3.4:1 | 3.3:1 |
| `link-rule` on `surface` | 3.1:1 | 3.0:1 |
| `link-rule` on `raised` | 3.6:1 | 3.1:1 |
| `line` on `paper` | 1.4:1 | 1.4:1 |

`accent` and `link-rule` are graphical: each meets the 3:1 floor for non-text marks on paper, surface and raised, and
neither is used for text. `line` is a hairline that separates; nothing depends on seeing it.

## The diagram colours stay out of the chrome

The diagrams' colours carry meaning, one per layer or service. Their reference values are these, from the visual
vocabulary for example diagrams (§2.3, colour):

| Role | Light | Dark |
|---|---|---|
| Layer I, the gossip KV | `#0969da` | `#58a6ff` |
| Layer II, the signal mesh | `#9a6700` | `#d29922` |
| Layer III, consensus | `#1a7f37` | `#3fb950` |
| Capabilities, agents, provisioning | `#8250df` | `#a78bfa` |
| Companions | `#1b7c83` | `#39c5bb` |
| Gateway, authority, the external edge | `#59636e` | `#8b949e` |
| Audit, evidence, replay | `#bf3989` | `#db61a2` |
| Refusal or failure, only | `#cf222e` | `#f85149` |

The chrome never reads them: no header, link, button, rule or admonition takes a diagram colour. A diagram may use the
chrome's neutrals for its ground, its edges and its labels, including `muted` for labels. The gateway is told apart
from other nodes by its glyph, never by colour alone, so a `muted` label beside a gateway-grey node is not read as a
gateway. `docs/wiki/dev/examples-layer-matrix.html` still draws audit in red; the audit-colour change moves it to
these values.

## The mark

The mark is one continuous stroke that branches twice and has no centre: no dots, no hubs, nothing the eye reads as a
node, so it never competes with the diagrams' node glyphs. It is always ink; from 24 px up, the main thread's leading
end is the accent, the growing tip. A mark that carries the tip is never set under 24 px. At 16 px the favicon is a
separate cut with one branch and a 2-unit stroke, ink only.

`mark.svg` and `favicon.svg` follow the viewer's operating-system colour scheme (`prefers-color-scheme`); a file in an
`<img>` cannot see a page's own theme switch. A page with a theme switch inlines the mark and colours its strokes from
the tokens, so the mark follows the page. Where the mark cannot be inlined, such as a deck or an image in a README,
use the fixed cut for the ground: `mark-light.svg` on a light ground, `mark-dark.svg` on a dark one.

## The thread

The thread appears in three places:

- the mark;
- the home hero, where it grows in once on load, branch by branch, ending in the tip, and never loops; with reduced
  motion it is drawn still;
- once under a chapter's title, as a short ink thread.

It never appears:

- as a background, grid, texture or pattern;
- inside a diagram, which uses its own glyphs and edges;
- more than once per screen, besides the mark in the header;
- as roots, leaves or fungi.

Every other rule, divider and border is a straight hairline in `line`.

## Open points

- Test the longest real page titles at 360 px with the semi-condensed width. If third-level headings still wrap
  badly in Martian Mono, set them in the body face.
- Check the olive tip's visibility on real screens, in both schemes.
- Refine the mark's curves in a later pass.
