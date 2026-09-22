# Page side of `check_sema_tree_is_current.sh`: locate the fenced `src/`
# inventory blocks of `.claude/docs/sema/tree.md` and compare or replace them
# against the per-crate blocks the gate generated.
#
# Invoked as
#     awk -v mode=check|write -v page=<path> -v blocks="<path> <path>" \
#         -f sema_tree_page.awk
# and driven entirely from BEGIN: the page and the block files are inputs to be
# read, not a stream to be filtered, and the page must be in hand line by line
# before a block boundary can be recognised in it.
#
# A block opens at a ``` fence whose next line is `src/` and closes at the next
# fence; its body runs from the `src/` line to the line before that fence. The
# page holds one block per inventoried crate, in the order the gate hands them.
#
# `mode=check` prints the rows that disagree and exits 1 (only the first dozen,
# so a wholly stale page does not bury the reason it is stale). `mode=write`
# prints the page with each block body replaced, and exits 1 without writing
# anything the caller can use when the page does not hold one block per crate.
BEGIN {
  nblk = split(blocks, bf, " ")
  for (k = 1; k <= nblk; k++) {
    cnt[k] = 0
    while ((getline l < bf[k]) > 0) {
      cnt[k]++
      want[k, cnt[k]] = l
    }
    close(bf[k])
  }

  np = 0
  while ((getline l < page) > 0) {
    np++
    pg[np] = l
  }
  close(page)

  found = 0
  i = 1
  while (i <= np) {
    t = pg[i]
    gsub(/^[ \t]+/, "", t)
    gsub(/[ \t]+$/, "", t)
    if (t != "```") {
      if (mode == "write") print pg[i]
      i++
      continue
    }

    u = pg[i + 1]
    gsub(/^[ \t]+/, "", u)
    gsub(/[ \t]+$/, "", u)
    if (u != "src/") {
      if (mode == "write") print pg[i]
      i++
      continue
    }

    # The block: `src/` and its rows, up to but not including the closing fence.
    found++
    start = i + 1
    j = i + 2
    while (j <= np) {
      v = pg[j]
      gsub(/^[ \t]+/, "", v)
      gsub(/[ \t]+$/, "", v)
      if (v == "```") break
      j++
    }

    if (mode == "write") {
      print pg[i]
      for (r = 1; r <= cnt[found]; r++) print want[found, r]
    } else {
      have = j - start
      m = (have < cnt[found]) ? have : cnt[found]
      for (r = 1; r <= m; r++) {
        a = pg[start + r - 1]
        sub(/[ \t]+$/, "", a)
        if (a != want[found, r]) {
          bad = 1
          if (reported < 12) {
            printf "  block %d: page has '%s', the tree says '%s'\n", found, a, want[found, r]
            reported++
          }
        }
      }
      if (have != cnt[found]) {
        bad = 1
        if (reported < 12) {
          printf "  block %d: page lists %d rows, the tree has %d\n", found, have, cnt[found]
          reported++
        }
      }
    }

    i = j
  }

  if (found != nblk) {
    printf "the page holds %d inventory block(s); %d crate(s) are inventoried\n", found, nblk
    exit 1
  }
  if (bad) exit 1
  exit 0
}
