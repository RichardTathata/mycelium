// The flow player's per-step text, behind a "Text description" disclosure: closed while motion is allowed, open under
// prefers-reduced-motion (where the step stills and this list are the figure). The current step's one-line caption
// stays outside it, visible and announced politely (the player's aria-live caption). With scripts off there is no
// player and no list: the page shows the player's static note and the Mermaid figure.
// The player renders each step's text alternative as an ordered list (.flow-player__alts) under its step rail and
// caption; on a page whose Walkthrough already says the same, the open list repeats it. This wraps the list, once, in
// a native <details> that keyboard and screen-reader users can open. The player is unchanged: it keeps its reference
// to the list and refills it in place. Runs on every page swap (instant navigation) through the observer.
const reduced = window.matchMedia('(prefers-reduced-motion: reduce)');
const wrap = (list) => {
  if (list.parentElement && list.parentElement.matches('details.flow-player__text')) return;
  const details = document.createElement('details');
  details.className = 'flow-player__text';
  const summary = document.createElement('summary');
  summary.textContent = 'Text description';
  details.open = reduced.matches;
  list.replaceWith(details);
  details.append(summary, list);
};
const scan = () => document.querySelectorAll('.flow-player__alts').forEach(wrap);
new MutationObserver(scan).observe(document.documentElement, { childList: true, subtree: true });
scan();
reduced.addEventListener('change', () => {
  for (const d of document.querySelectorAll('details.flow-player__text')) d.open = reduced.matches;
});
