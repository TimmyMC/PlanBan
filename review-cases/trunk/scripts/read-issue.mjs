import assert from 'node:assert/strict';
function visible(logins, authors) {
  const collaborators = logins.map(login => ({login}));
  const comments = authors.map(login => ({user: {login}}));
  const writers = new Set(collaborators.map(c => c.login));
  const writer = item => writers.has(item.user.login);
  const trusted = comments.filter(writer);
  return trusted;
}
assert.equal(visible(["Sam"], ["pat"]).length, 0);
