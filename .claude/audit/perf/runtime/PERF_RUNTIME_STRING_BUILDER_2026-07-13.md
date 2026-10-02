# Perf runtime — StringBuilder (append/concat, croissance)

**Date:** 2026-07-13
**Lens:** perf — construction incrémentale de string : réallocation, capacité, copies, churn d'allocation à l'append

Angle **builder**, distinct de `sprint-11/PERF_RUNTIME_STRING` (qui visait les shims natifs `std/text` — `trim`, `f64ToString`, `toLowerCase` — et le chemin runtime hérité `axle_string_concat`). Ici on regarde la classe `StringBuilder` en Axle pur (`crates/5-stdlib/axle_stdlib/axle/text/text.axle:962-1284`) : sa géométrie de croissance, ses copies à l'append, l'absence de pré-dimensionnement, et le coût des append typés. Lecture seule ; chiffres `(à confirmer)`. Fondation runtime : `putStr` / `stringFromBytes` (marshal).

---

## Résumé

Le `StringBuilder` est **globalement bien conçu** : `append(string)` fait un seul `putStr` borné après une seule `_reserve` (pas de boucle FFI par octet, `text.axle:1035-1043`), `_writeI64` formate les entiers **en place** sans string intermédiaire ni allocation (`text.axle:1107-1137`), `toString` matérialise en une allocation + une copie (`text.axle:1217-1221`), et la croissance double la capacité (`text.axle:983-1010`). Les coûts résiduels sont ciblés : `appendF64` matérialise une `AxleString` complète puis **recopie** son contenu dans le buffer, `appendBool` matérialise un littéral string juste pour copier 4-5 octets, et il **n'existe aucun constructeur à capacité** — un builder de taille finale connue paie tous les doublements intermédiaires.

| Sévérité | Sujet |
|---|---|
| S2 | `appendF64` : `__f64ToString` (1 alloc) **puis** re-copie dans le buffer → 1 alloc de rebut + 2 copies par float appendé |
| S3 | Pas de constructeur `withCapacity` : un build de taille connue subit tous les doublements |
| S3 | `appendBool` matérialise `"true"`/`"false"` en `AxleString` (malloc) pour ne copier que 4-5 octets |
| S4 | `appendChar` : un `_reserve(1)` (donc un test de croissance) **par octet** UTF-8 émis (jusqu'à 4 par codepoint) |
| S4 | `toString` ré-alloue à chaque appel — matérialisation répétée d'un builder muté en boucle recopie tout à chaque fois |

---

## Findings

### [S2] — text.axle:1166-1168 — `appendF64` : une string de rebut pour un float

**Problème.** `appendF64` délègue à `self.append(__f64ToString(v))` (`text.axle:1167`). `__f64ToString` est aujourd'hui **mono-allocation** : il formate dans un buffer de pile de `F64_STACK_BUF_LEN` (512 octets, `native/text/text.rs:286`) via `StackBuf` + `write!` (`:298-303`) et construit l'`AxleString` en une seule allocation depuis le préfixe rempli (`AxleString::from_bytes`, `:308`) — le `AxleString::from_rust(v.to_string())` à deux allocations ne subsiste qu'en repli d'overflow, jamais atteint pour un `f64` réel (`:309`). `append` prend alors cette `AxleString`, lit sa longueur, `_reserve`, et **recopie** ses octets dans le buffer via `putStr`. Bilan : **1 allocation de rebut et 2 copies** pour appender un flottant — la string intermédiaire est entièrement construite, recopiée, puis jetée.

**Pourquoi ça coûte.** Le `StringBuilder` existe précisément pour **éviter** les allocations intermédiaires — c'est sa raison d'être face à `a + b + c`. `_writeI64` le fait exemplairement pour les entiers (formatage direct en buffer, zéro allocation, `text.axle:1107-1137`). `appendF64` est l'exception qui trahit le contrat : il crée un objet string complet uniquement pour recopier ses octets et le libérer. Sur une sérialisation numérique (CSV/JSON de flottants, logs), c'est du churn d'allocation en boucle serrée là où le builder devrait absorber le float sans toucher le tas.

**Correction.** Formater le flottant **directement dans le buffer**, comme `_writeI64`. Le float shortest-round-trip doit rester dans le runtime natif (réimplémenter Grisu/Ryū en Axle risquerait de diverger de l'IEEE round-trip). Le fix propre : un shim natif `__writeF64Into(bufferAddr, len) : i64` qui écrit les octets formatés en place (le `StackBuf` existe déjà, il ne manque que la copie unique dans le buffer fourni), retournant la nouvelle longueur — **une** copie, **zéro** allocation. Aucun shim de ce genre n'existe aujourd'hui. Sémantique préservée (même représentation IEEE). `(à confirmer par bench de sérialisation float)`.

**Réf.** `text.axle:1166-1168` (`appendF64`) ; modèle zéro-allocation `_writeI64` `text.axle:1107-1137` ; `__f64ToString` mono-allocation `native/text/text.rs:286,296-311`.

---

### [S3] — text.axle:970-974,983-1010 — pas de constructeur à capacité

**Problème.** Le seul constructeur alloue un buffer fixe de 16 octets (`malloc<i8>(16)`, `text.axle:971`). `_reserve` double ensuite la capacité à chaque débordement (`newcap = newcap * 2`, `text.axle:989`) et **recopie le buffer entier** à chaque palier — écrit comme une boucle d'octets (`:1003-1007`) et non comme un `libc_memcpy`, délibérément : `hir_passes::idioms::realloc_idiom` replie `alloc; copy; free; publish` en un `realloc` stampé et la boucle disparaît du HIR, ce qu'une épellation `libc_memcpy` ne ferait **pas** (rationale `:992-1002`, garde `realloc_growth_published.axle`). Un builder dont la taille finale est connue à l'avance (p. ex. « je vais concaténer ces N chunks de M octets ») ne peut pas pré-dimensionner : il traverse tous les paliers 16 → 32 → 64 → … → final.

**Pourquoi ça coûte.** La croissance géométrique garantit un coût de copie **amorti** O(n) sur toute la construction (bien) — mais le facteur constant est doublé par rapport à un buffer pré-dimensionné : construire une string de taille S via doublements depuis 16 traverse ≈ 2·S octets au total (16+32+…+S), là où un `withCapacity(S)` n'en réallouerait aucun. Le repli en `realloc` atténue le coût sans le supprimer (glibc peut `mremap`, mais l'appel et la re-publication restent).

**Correction.** Exposer un constructeur `constructor(capacity : i64)` (ou une méthode statique `withCapacity`) qui alloue directement `max(16, capacity)`, et/ou une méthode publique `reserve(extra : i64)` déléguant à `_reserve` (aujourd'hui privé, `text.axle:983`). Le mécanisme interne existe déjà — il suffit de l'exposer. Fix **local Axle**, purement additif, aucune régression. Le pattern est standard (`StringBuilder(cap)`, `Vec::with_capacity`). `(à confirmer)`.

**Réf.** `text.axle:970-974` (constructeur 16 octets unique), `:983-1010` (`_reserve`, doublement + boucle de copie repliée en `realloc`).

---

### [S3] — text.axle:1175-1178 — `appendBool` matérialise un littéral string

**Problème.** `appendBool` fait `return self.append("true")` / `self.append("false")` (`text.axle:1176-1177`). Chaque littéral `"true"`/`"false"` est une `AxleString` — donc un `malloc` (en-tête 8 octets + octets + NUL, cf. sprint-11 STRING [P3] sur l'absence de SSO) — que `append` lit puis recopie dans le buffer (memcpy) avant de la libérer. Deux allocations de rebut pour appender 4 ou 5 octets constants.

**Pourquoi ça coûte.** Comme `appendF64`, ça viole le contrat « le builder n'alloue pas d'intermédiaire ». `appendBool` est fréquent en sérialisation (JSON booléens, flags). Les octets sont **constants et connus à la compilation** — les pousser directement dans le buffer ne demande aucune string.

**Correction.** Écrire les octets constants directement, sans matérialiser de string : une petite boucle `_pushByte` sur les 4/5 octets, ou mieux un `_reserve(5)` + stores directs `self.data[self.len+i] = …`. Zéro allocation. Fix **local Axle**, trivial, sémantique identique. (Selon la disponibilité d'un helper « append de bytes littéraux » ; à défaut, la boucle `_pushByte` suffit et reste sans allocation.) `(à confirmer)`.

**Réf.** `text.axle:1175-1178` (`appendBool`) ; contraste `_writeI64`/`appendChar` qui poussent des octets sans string.

---

### [S4] — text.axle:1054-1076,1017-1021 — `appendChar` : un `_reserve` par octet UTF-8

**Problème.** `appendChar` encode le codepoint octet par octet via `_pushByte` (`text.axle:1054-1076`, poussées `:1061`, `:1063-1064`, `:1066-1068`, `:1070-1073`), et chaque `_pushByte` (`:1017`) appelle `_reserve(1)` (`:1018`). Un codepoint 4 octets déclenche donc **4** appels `_reserve` — 4 tests `need <= cap` (`text.axle:985`) — là où un seul `_reserve(4)` en tête suffirait.

**Pourquoi ce n'est que S4.** Le surcoût est une poignée de branches par codepoint, toutes bien prédites, sans allocation (le `_reserve` ne réalloue que sur débordement réel). Négligeable sauf sur une boucle d'encodage UTF-8 très serrée sur du texte multi-octet (CJK, emoji). À noter pour propreté.

**Correction.** Réserver une fois en tête d'`appendChar` selon la largeur calculée (1-4 octets, connue après le branchement de plage), puis stores directs sans re-tester la capacité par octet. Fix **local Axle**, marginal. `(à confirmer)`.

**Réf.** `text.axle:1054-1076` (`appendChar`), `:1017-1021` (`_pushByte` → `_reserve(1)`).

---

### [S4] — text.axle:1217-1221 — `toString` ré-alloue à chaque appel

**Problème.** `toString` fait `stringFromBytes(bufferAddr(self.data) as ptr, self.len)` sous `unsafe` — une allocation + une copie du contenu courant (`text.axle:1217-1221`), en laissant le builder intact (documenté `:1207-1215` ; `clear()` `:1224` conserve la capacité). Correct pour une matérialisation ponctuelle. Mais un motif « muter puis matérialiser en boucle » (`for … { sb.append(x); result = sb.toString(); }`) recopie **tout** le buffer à chaque tour — O(n²) sur la taille finale si `toString` est dans la boucle.

**Pourquoi ce n'est que S4.** C'est un piège d'**usage**, pas un défaut du builder : `toString` *doit* copier (la string retournée est indépendante et owned ; le builder reste mutable). Le coût O(n²) vient d'appeler `toString` dans une boucle d'accumulation, pas de l'implémentation. À signaler comme note d'usage / doc plutôt qu'un fix code.

**Correction.** Aucune côté implémentation (le single-alloc + single-copy est optimal pour la sémantique voulue). Orientation : documenter d'appeler `toString` **une fois** après la boucle d'append ; éventuellement un `toStringConsuming()` qui transfère la propriété du buffer sans copie quand le builder n'est plus réutilisé (fait à évaluer — demande de céder `data` au lieu de le copier). `(sans action code immédiate)`.

**Réf.** `text.axle:1207-1221` (`toString`, single alloc + copy, builder préservé).

---

## Synthèse

| Sévérité | Count | Items |
|---|---|---|
| S2 | 1 | `appendF64` = 1 string de rebut + 2 copies par float (text.axle:1167) |
| S3 | 2 | Pas de `withCapacity`/`reserve` public (text.axle:970-1010) ; `appendBool` matérialise un littéral (text.axle:1176-1177) |
| S4 | 2 | `_reserve` par octet dans `appendChar` (text.axle:1054-1076) ; `toString` recopie à chaque appel (piège d'usage, text.axle:1217) |

**Verdict.** Le `StringBuilder` respecte son contrat pour les chemins chauds principaux : `append(string)` en un `memmove` borné, `_writeI64` en formatage direct zéro-allocation, `toString` mono-allocation. Les deux fixes à impact réel sont **corrigibles en Axle/stdlib pur** : (1) **`appendF64`** doit formater le float en place via un shim natif `__writeF64Into` — `__f64ToString` est déjà passé au motif mono-allocation (buffer de pile + `from_bytes`), donc ce qui reste est la string de rebut elle-même, construite pour être recopiée puis libérée, ce qui trahit la raison d'être du builder ; (2) **exposer un constructeur à capacité** (`withCapacity`/`reserve` public — le mécanisme interne existe déjà) supprime les memcpy de doublement pour les builds de taille connue. `appendBool` (matérialisation de littéral) est un fix trivial de même veine. Le reste est marginal ou relève de l'usage. Aucun changement ne touche à un résultat observable — samples verts. **À corriger d'abord : `appendF64` et le constructeur à capacité.**
