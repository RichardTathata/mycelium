#!/usr/bin/env python3
"""Write a scene without counting milliseconds: copy this file out of the repository, change the example, run it.

    python3 my-scene.py > docs/examples/scenes/<slug>.scene.jsonl

What is committed is the scene; this file is only a way to write one. The format is docs/examples/traces/FORMAT.md, the
signs are docs/examples/reading-the-diagrams.md, and the 23 scenes docs/examples/scenes/p*.scene.jsonl are patterns to
start from. Then run: node docs/assets/viz/generic.test.mjs, scripts/check-scene-names.py, scripts/scene-to-mermaid.mjs --write.
"""
import json

GLIDE = 750


class Scene:
    def __init__(self, title, descr, patterns, anchors, **header):
        """`descr`: the whole scene in one or two sentences. `anchors`: the library files whose names the scene uses."""
        self.header = dict(format='mycelium-flow-trace', version=2, source='authored', title=title, descr=descr,
                           patterns=patterns, anchors=anchors, **header)
        self.components, self.groups, self.domains, self.edges, self.steps, self.events = [], [], [], [], [], []
        self.start = 0

    def add(self, id, kind, label, layer, x, y, x2=None, y2=None, **more):
        """A glyph at (x, y) of the wide picture, and (x2, y2) of the tall one; fractions of the stage from the top left.
        Without x2 and y2 the tall picture turns the wide one on its side. `deco`: {decoration: {property: value}}."""
        deco = more.pop('deco', None)
        c = dict(id=id, kind=kind, label=label, layer=layer, x=x, y=y)
        if x2 is not None:
            c.update(x2=x2, y2=y2)
        if deco:
            c['decorations'] = [dict(deco=d, **p) for d, p in deco.items()]
        self.components.append({**c, **more})

    def group(self, id, label, layer, members, floor=None):
        g = dict(id=id, label=label, layer=layer, members=members)
        if floor:
            g['decorations'] = [dict(deco='floor', **floor)]
        self.groups.append(g)

    def domain(self, id, label, members):
        self.domains.append(dict(id=id, label=label, members=members))

    def edge(self, *pairs):
        """'a b' draws the route between a and b."""
        for a, b in (p.split() for p in pairs):
            self.edges.append({'id': f'{a}-{b}', 'from': a, 'to': b})

    def step(self, label, at, alt, hold=1200):
        """The next step: a short name, the glyph where it happens, and what the reader is told. The times given after it
        count from its start."""
        if self.events:
            self.start = max(e['t'] + (GLIDE if e['ev'] == 'msg' else 0) for e in self.events) + hold
        n = len(self.steps) + 1
        self.steps.append(dict(n=n, label=label, t=self.start, at=at, alt=alt))
        self.events.append(dict(t=self.start, ev='step', n=n))

    def _at(self, at, **e):
        self.events.append(dict(t=self.start + 150 + at, **e))

    def send(self, kind, a, b, at=0, **fields):
        """A message from a to b: outcome, label, layer, rule, reason, scope, route, relay, copy, reply, rung."""
        self._at(at, ev='msg', kind=kind, **{'from': a, 'to': b}, **fields)

    def set(self, on, at=0, rule=None, reason=None, **props):
        """A state of a glyph (value, held, suspect, dead, ttl_ms, elected), or members=[…] of a group. A message takes
        750 ms, so what it changes is set 750 later."""
        self._at(at, ev='state', on=on, set=props, **{k: v for k, v in dict(rule=rule, reason=reason).items() if v})

    def deco(self, on, deco, at=0, **props):
        """A property of a decoration: chip, slot, quorum, mandate, chain, buckets, trace, cards, bins, gauge, floor, cert, offers."""
        self._at(at, ev='state', on=on, deco=deco, set=props)

    def other(self, ev, at=0, **fields):
        """add or remove (on=…), partition or heal (edges=[…]), note (text=…)."""
        self._at(at, ev=ev, **fields)

    def text(self):
        events = sorted(self.events, key=lambda e: e['t'])
        end = max(e['t'] + (GLIDE if e['ev'] == 'msg' else 0) for e in events) + 1200
        header = {**self.header, 'duration_ms': end, 'components': self.components, 'groups': self.groups,
                  'domains': self.domains, 'edges': self.edges, 'steps': self.steps}
        lines = [{k: v for k, v in header.items() if v != []}]
        lines += [{'t': e['t'], 'seq': i, **{k: v for k, v in e.items() if k != 't'}} for i, e in enumerate(events, 1)]
        return ''.join(json.dumps(l, ensure_ascii=False, separators=(',', ':')) + '\n' for l in lines)


if __name__ == '__main__':
    s = Scene('One node tells another', 'A fridge writes what it holds, and the next fridge hears of it.', ['P1'],
              ['src/rules.rs'], example='<program>')
    s.add('a', 'node', 'fridge 1', 'I', .25, .5)
    s.add('b', 'node', 'fridge 2', 'I', .75, .5)
    s.edge('a b')
    s.step('write', 'a', 'Fridge 1 writes that it holds five loaves.')
    s.send('kv_write', 'a', 'a')
    s.set('a', value='5')
    s.step('tell', 'b', 'The write travels to fridge 2, and both hold the same.')
    s.send('gossip', 'a', 'b')
    s.set('b', value='5', at=750)
    print(s.text(), end='')
