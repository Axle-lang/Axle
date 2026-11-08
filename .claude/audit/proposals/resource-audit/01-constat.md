# 01 — Constat : ce qu'on sait déjà, ce qui manque

## Ce qui existe, par couche

| Couche | Pièce | Ce qu'elle donne |
|---|---|---|
| sema | `alloc_routing`, `escape_promote`, `drop_insertion`, `buf_count` / `len_source` / `field_len` | le tier de chaque allocation, sa taille ou son compte quand il est constant, où le bloc est libéré |
| sema | `value_range`, `relational` (+ interprocédural, entry facts), `loop_bounds_hoist`, noyau d'induction (`Poly`, `Recurrence`) | intervalles, relations `i < n ≤ size`, **formes affines des indices et des nombres d'itérations** |
| sema | journal de décisions | pour chaque refus, le prémisse manquant et ce qui le lèverait |
| codegen | attribution IR → nœud HIR | quel nœud a produit quelle valeur SSA (`-O0`) |
| MCP | `axle_why`, `axle_own`, `axle_facts`, `axle_hir why:`, `axle_llvm`, `axle_matrix`, `axle_trace` | les décisions, les fuites déclarées, les comptes d'IR et de HIR par cellule |
| runtime | `profile/` : arbre par thread, `calls`, `self_ns`, `alloc`, `live`, `peak` par chemin | la mesure d'exécution par chemin d'appel |
| runtime | `--alloc-stats` : tally + histogramme des tailles | la distribution globale des tailles demandées |
| CLI | `axle profile` : rapport coloré + `<n>.cpu.svg` / `<n>.ram.svg` | la lecture humaine |

## Ce qui manque

### A. Pour la mémoire

1. **Aucune plage.** Le compilateur sait qu'un site est `heap` et que son compte est `n`, mais
   personne ne le multiplie par une borne de boucle, ni ne l'additionne à travers les appels.
   Le hover LSP de tier (prêt, non construit) s'arrête à l'étiquette.
2. **Aucune distinction « pic » / « retenu » / « alloué au total » côté statique**, alors
   que le dynamique les distingue déjà (`peak`, `live`, `alloc`). Les comparer exige les mêmes trois colonnes.
3. **Le dynamique est aveugle à une moitié des allocations** (§42, §493.1) : arènes,
   `Shared<T>`, frames de coroutine, piles de tâches. Un « où est passée la RAM » qui oublie
   `Shared<T>` ment sur les programmes les plus intéressants.
4. **Pas de temps.** Aucune série « mémoire vive en fonction du temps » : on ne voit ni la
   montée monotone d'une fuite, ni l'instant du pic, ni qui tenait quoi à cet instant.
5. **Pas de site.** L'attribution s'arrête à la **fonction**. « `hot()` alloue 400 Mo » ne
   dit pas lequel de ses six `new`.

### B. Pour le CPU

1. **Seulement du temps mural**, donc bruité et non reproductible. Rien d'exact à citer dans
   une revue : « 12 % » change d'une exécution à l'autre.
2. **Pas de compte d'exécution par ligne.** On ne sait pas combien de fois une boucle interne
   a tourné, ni si la garde de bornes restante est franchie un million de fois.
3. **Pas de pile à un instant.** Ni « la pile quand la mémoire a franchi 512 Mo », ni la
   profondeur maximale de récursion, ni les octets de pile native consommés.
4. **Pas de lien avec l'optimiseur.** Rien ne dit « ce site a coûté N instructions à `-O0` et
   M à `-O3` » : on lit deux dumps à la main (§307 en témoigne).

### C. Pour un agent

1. **Aucun outil.** §492 : `axle_mcp` n'a rien qui exécute pour mesurer ; `axle_run` ne
   porte pas les hooks.
2. **Une sortie faite pour un humain** : couleurs, colonnes alignées sur un terminal, SVG.
   Pas de sortie machine sur la CLI (§93), pas d'ASCII bornée et déterministe.
3. **Pas de balayage.** Aucun moyen de demander « comment ça évolue quand `n` croît », ni
   d'analyser un corps seul avec des entrées choisies.
4. **Pas de contrôle croisé.** Une analyse statique de coût non sûre ne serait détectée
   par rien ; une mesure qui sous-compte non plus.

## Ce qu'un agent fait à la place aujourd'hui

Il lance `axle build --emit=llvm`, lit quelques centaines de lignes d'IR, compte des `call
@malloc` à la main, lance `axle build --alloc-stats` et compare deux tallies (valable
seulement en différentiel, §42), ou parcourt `axle profile` dans un terminal. Chaque étape
est du texte non borné, non déterministe, et l'agent en tire des **hypothèses**, pas des faits.

## Ce que l'IR donne, et ce qu'un listing doit donner **en plus**

L'IR répond bien à : « quelle instruction exacte est émise », « la boucle est-elle
vectorisée », « quelle forme a l'appel ». Le listing doit les couvrir par des **comptes**
(instructions, gardes restantes, `vector.body` présent) et ajouter ce que l'IR n'a pas :

| Colonne | IR | Listing annoté |
|---|---|---|
| ligne et colonne source | non | oui, clé primaire |
| nœud HIR et son genre | non | oui |
| tier, plage d'octets, vie du bloc | non | oui |
| raison d'un refus (« garde conservée car… ») | non | oui, du journal |
| nombre d'exécutions | non | oui, avec le profil |
| instructions émises à `-O0` / `-O3` | oui, à compter | oui, par nœud |
| stable d'un niveau d'optimisation à l'autre | non | oui, clé = nœud |
