// The flow player's per-step text, behind a "Text description" disclosure.
// The player renders each step's text alternative as an ordered list (.flow-player__alts) under its step rail and
// caption; on a page whose Walkthrough already says the same, the open list repeats it. This wraps the list, once, in
// a closed <details> that keyboard and screen-reader users can open. The player is unchanged: it keeps its reference
// to the list and refills it in place. Runs on every page swap (instant navigation) through the observer.
const wrap = (list) => {
  if (list.parentElement && list.parentElement.matches('details.flow-player__text')) return;
  const details = document.createElement('details');
  details.className = 'flow-player__text';
  const summary = document.createElement('summary');
  summary.textContent = 'Text description';
  list.replaceWith(details);
  details.append(summary, list);
};
const scan = () => document.querySelectorAll('.flow-player__alts').forEach(wrap);
new MutationObserver(scan).observe(document.documentElement, { childList: true, subtree: true });
scan();
