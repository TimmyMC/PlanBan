import assert from 'node:assert/strict';
function labels(blockers) {
  return blockers.map(b => b.url);
}
