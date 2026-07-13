# Perf runtime — StringBuilder (append/concat, croissance)

**Date:** 2026-07-13
**Lens:** perf — construction incrémentale de string : réallocation, capacité, copies, churn d'allocation à l'append

Angle **builder**, distinct de `sprint-11/PERF_RUNTIME_STRING` (qui visait les shims natifs `std/text` — `trim`, `f64ToString`, `toLowerCase` — et le chemin runtime hérité `axle_string_concat`). Ici on regarde la classe `StringBuilder` en Axle pur (`crates/axle_stdlib/axle/text/text.axle:820-1100`) : sa géométrie de croissance, ses copies à l'append, l'absence de pré-dimensionnement, et le coût des append typés. Lecture seule ; chiffres `(à confirmer)`. Fondation runtime : `putStr` / `stringFromBytes` (marshal), `libc_memcpy`.

---

## Résumé

Le `StringBuilder` est **globalement bien conçu** : `append(string)` fait un seul `memmove` borné via `putStr` (pas de boucle FFI par octet, `text.axle:887-897`), `_writeI64` formate les entiers **en place** sans string intermédiaire ni allocation (`text.axle:959-989`), `toString` matérialise en une allocation + une copie (`text.axle:1069-1073`), et la croissance double la capacité (`text.axle:850-869`). Les coûts résiduels sont ciblés : `appendF64` retombe sur `__f64ToString` (double allocation runtime) puis **recopie** le résultat dans le buffer (3 allocations pour un float), `appendBool` matérialise un littéral string juste pour copier 4-5 octets, et il **n'existe aucun constructeur à capacité** — un builder de taille finale connue paie tous les doublements intermédiaires (chacun un `memcpy` du buffer entier).

| Sévérité | Sujet |
|---|---|
| S2 | `appendF64` : `__f64ToString` (2 allocs runtime) **puis** re-copie dans le buffer → 3 allocs + 2 copies par float appendé |
| S3 | Pas de constructeur `withCapacity` : un build de taille connue subit tous les doublements (chacun un `memcpy` du buffer complet) |
| S3 | `appendBool` matérialise `"true"`/`"false"` en `AxleString` (malloc) pour ne copier que 4-5 octets |
| S4 | `appendChar` : un `_reserve(1)` (donc un test de croissance) **par octet** UTF-8 émis (jusqu'à 4 par codepoint) |
| S4 | `toString` ré-alloue à chaque appel — matérialisation répétée d'un builder muté en boucle recopie tout à chaque fois |

---

## Findings

### [S2] — text.axle:1016-1020 — `appendF64` : trois allocations pour un float

**Problème.** `appendF64` délègue à `self.append(__f64ToString(v))` (`text.axle:1019`). Or `__f64ToString` (couvert par sprint-11 STRING [P1-hot]) fait déjà **deux** allocations : `v.to_string()` (malloc #1, une `String` Rust) puis `AxleString::from_rust` (scan NUL + `alloc_string`, malloc #2 + memcpy). `append` prend alors cette `AxleString`, lit sa longueur, `_reserve`, et **recopie** ses octets dans le buffer via `putStr` (memcpy #3). Bilan : **3 allocations et 2-3 memcpy** pour appender un flottant — dont la string intermédiaire entièrement construite puis jetée.

**Pourquoi ça coûte.** Le `StringBuilder` existe précisément pour **éviter** les allocations intermédiaires — c'est sa raison d'être face à `a + b + c`. `_writeI64` le fait exemplairement pour les entiers (formatage direct en buffer, zéro allocation, `text.axle:959-989`). `appendF64` est l'exception qui trahit le contrat : il crée un objet string complet uniquement pour recopier ses octets et le libérer. Sur une sérialisation numérique (CSV/JSON de flottants, logs), c'est du churn d'allocation en boucle serrée là où le builder devrait absorber le float sans toucher le tas.

**Correction.** Formater le flottant **directement dans le buffer**, comme `_writeI64`. Le float shortest-round-trip reste dans le runtime natif (réimplémenter Grisu/Ryū en Axle risquerait de diverger de l'IEEE round-trip — `text.axle:1011-1014` le dit). Le fix propre : un shim natif `__writeF64Into(bufferAddr, len) : i64` qui écrit les octets formatés en place (buffer de pile natif + `memcpy` unique dans le buffer du builder fourni), retournant la nouvelle longueur — **une** copie, **zéro** allocation intermédiaire. À défaut de toucher au natif : au minimum aligner `__f64ToString` sur le motif mono-allocation (buffer de pile + `from_bytes`, déjà tracé sprint-11 STRING [P1-hot]) supprime une des trois allocations. Sémantique préservée (même représentation IEEE). `(à confirmer par bench de sérialisation float)`.

**Réf.** `text.axle:1016-1020` (`appendF64`) ; modèle mono-allocation `_writeI64` `text.axle:959-989` ; racine `__f64ToString` — sprint-11 STRING [P1-hot] `native/text/text.rs:274-277`.

---

### [S3] — text.axle:837-841,850-869 — pas de constructeur à capacité

**Problème.** Le seul constructeur alloue un buffer fixe de 16 octets (`text.axle:838`). `_reserve` double ensuite la capacité à chaque débordement (`text.axle:853-857`), **chaque doublement recopiant le buffer entier** via `libc_memcpy` (`text.axle:864-866`). Un builder dont la taille finale est connue à l'avance (p. ex. « je vais concaténer ces N chunks de M octets ») ne peut pas pré-dimensionner : il traverse tous les paliers 16 → 32 → 64 → … → final, et chaque palier `memcpy` tout le contenu accumulé.

**Pourquoi ça coûte.** La croissance géométrique garantit un coût de copie **amorti** O(n) sur toute la construction (bien) — mais le facteur constant est doublé par rapport à un buffer pré-dimensionné : construire une string de taille S via doublements depuis 16 copie ≈ 2·S octets au total (16+32+…+S), là où un `withCapacity(S)` copierait 0 octet de réallocation. Sur des builders volumineux (génération de code, gros JSON, rapports), c'est un memcpy global superflu du buffer à chaque palier.

**Correction.** Exposer un constructeur `constructor(capacity : i64)` (ou une méthode statique `withCapacity`) qui alloue directement `max(16, capacity)`, et/ou une méthode publique `reserve(extra : i64)` déléguant à `_reserve` (aujourd'hui privé, `text.axle:850`). Le mécanisme interne existe déjà — il suffit de l'exposer. Fix **local Axle**, purement additif, aucune régression. Le pattern est standard (`StringBuilder(cap)`, `Vec::with_capacity`). `(à confirmer)`.

**Réf.** `text.axle:837-841` (constructeur 16 octets unique), `:850-869` (`_reserve`, doublement + memcpy complet).

---

### [S3] — text.axle:1027-1030 — `appendBool` matérialise un littéral string

**Problème.** `appendBool` fait `return self.append("true")` / `self.append("false")` (`text.axle:1028-1029`). Chaque littéral `"true"`/`"false"` est une `AxleString` — donc un `malloc` (en-tête 8 octets + octets + NUL, cf. sprint-11 STRING [P3] sur l'absence de SSO) — que `append` lit puis recopie dans le buffer (memcpy) avant de la libérer. Deux allocations de rebut pour appender 4 ou 5 octets constants.

**Pourquoi ça coûte.** Comme `appendF64`, ça viole le contrat « le builder n'alloue pas d'intermédiaire ». `appendBool` est fréquent en sérialisation (JSON booléens, flags). Les octets sont **constants et connus à la compilation** — les pousser directement dans le buffer ne demande aucune string.

**Correction.** Écrire les octets constants directement, sans matérialiser de string : une petite boucle `_pushByte` sur les 4/5 octets, ou mieux un `_reserve(5)` + stores directs `self.data[self.len+i] = …`. Zéro allocation. Fix **local Axle**, trivial, sémantique identique. (Selon la disponibilité d'un helper « append de bytes littéraux » ; à défaut, la boucle `_pushByte` suffit et reste sans allocation.) `(à confirmer)`.

**Réf.** `text.axle:1022-1030` (`appendBool`) ; contraste `_writeI64`/`appendChar` qui poussent des octets sans string.

---

### [S4] — text.axle:906-928,876-880 — `appendChar` : un `_reserve` par octet UTF-8

**Problème.** `appendChar` encode le codepoint octet par octet via `_pushByte` (`text.axle:906-928`), et chaque `_pushByte` appelle `_reserve(1)` (`text.axle:877`). Un codepoint 4 octets déclenche donc **4** appels `_reserve` — 4 tests `need <= cap` (`text.axle:852`) — là où un seul `_reserve(4)` en tête suffirait.

**Pourquoi ce n'est que S4.** Le surcoût est une poignée de branches par codepoint, toutes bien prédites, sans allocation (le `_reserve` ne réalloue que sur débordement réel). Négligeable sauf sur une boucle d'encodage UTF-8 très serrée sur du texte multi-octet (CJK, emoji). À noter pour propreté.

**Correction.** Réserver une fois en tête d'`appendChar` selon la largeur calculée (1-4 octets, connue après le branchement de plage), puis stores directs sans re-tester la capacité par octet. Fix **local Axle**, marginal. `(à confirmer)`.

**Réf.** `text.axle:906-928` (`appendChar`), `:876-880` (`_pushByte` → `_reserve(1)`).

---

### [S4] — text.axle:1069-1073 — `toString` ré-alloue à chaque appel

**Problème.** `toString` fait `stringFromBytes(bufferAddr(self.data), self.len)` — une allocation + une copie du contenu courant (`text.axle:1069-1073`), en laissant le builder intact (documenté, `text.axle:1060-1061`). Correct pour une matérialisation ponctuelle. Mais un motif « muter puis matérialiser en boucle » (`for … { sb.append(x); result = sb.toString(); }`) recopie **tout** le buffer à chaque tour — O(n²) sur la taille finale si `toString` est dans la boucle.

**Pourquoi ce n'est que S4.** C'est un piège d'**usage**, pas un défaut du builder : `toString` *doit* copier (la string retournée est indépendante et owned ; le builder reste mutable). Le coût O(n²) vient d'appeler `toString` dans une boucle d'accumulation, pas de l'implémentation. À signaler comme note d'usage / doc plutôt qu'un fix code.

**Correction.** Aucune côté implémentation (le single-alloc + single-copy est optimal pour la sémantique voulue). Orientation : documenter d'appeler `toString` **une fois** après la boucle d'append ; éventuellement un `toStringConsuming()` qui transfère la propriété du buffer sans copie quand le builder n'est plus réutilisé (fait à évaluer — demande de céder `data` au lieu de le copier). `(sans action code immédiate)`.

**Réf.** `text.axle:1059-1073` (`toString`, single alloc + copy, builder préservé).

---

## Synthèse

| Sévérité | Count | Items |
|---|---|---|
| S2 | 1 | `appendF64` = 3 allocations/float (text.axle:1019) |
| S3 | 2 | Pas de `withCapacity`/`reserve` public (text.axle:837-869) ; `appendBool` matérialise un littéral (text.axle:1028-1029) |
| S4 | 2 | `_reserve` par octet dans `appendChar` (text.axle:906-928) ; `toString` recopie à chaque appel (piège d'usage, text.axle:1069) |

**Verdict.** Le `StringBuilder` respecte son contrat pour les chemins chauds principaux : `append(string)` en un `memmove` borné, `_writeI64` en formatage direct zéro-allocation, `toString` mono-allocation. Les deux fixes à impact réel sont **corrigibles en Axle/stdlib pur** : (1) **`appendF64`** doit formater le float en place (via un shim natif `__writeF64Into` ou au minimum aligner `__f64ToString` sur le motif mono-allocation) — il alloue aujourd'hui 3 fois pour un float, trahissant la raison d'être du builder ; (2) **exposer un constructeur à capacité** (`withCapacity`/`reserve` public — le mécanisme interne existe déjà) supprime les memcpy de doublement pour les builds de taille connue. `appendBool` (matérialisation de littéral) est un fix trivial de même veine. Le reste est marginal ou relève de l'usage. Aucun changement ne touche à un résultat observable — samples verts. **À corriger d'abord : `appendF64` et le constructeur à capacité.**
