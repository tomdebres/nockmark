// The new home page's script: an ES module, like every .js file here.
// Text that came from a sender goes in as text, never as HTML.

for (const out of document.querySelectorAll('[data-ranked]')) {
  fetch(`/leaderboard?track=${out.dataset.ranked}`)
    .then(res => {
      if (!res.ok) throw new Error(`leaderboard: ${res.status}`);
      return res.json();
    })
    .then(rows => {
      out.textContent = `${rows.filter(row => row.rank != null).length} ranked`;
    })
    .catch(() => {
      out.textContent = 'the runs didn’t load';
    });
}
