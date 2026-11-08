# 05 — Lancer un corps sur des entrées générées, et l'oracle qui relie les deux sources

## 1. Analyser un **corps**, pas seulement un programme

Deux besoins distincts, deux mécanismes :

| Besoin | Mécanisme | Exige |
|---|---|---|
| « que coûte `f(n)` pour tout `n` ? » | `axle_cost` (statique) sur `fn:f` | un programme qui passe sema ; `EntryPoint::Optional` dispense de `main` |
| « que coûte `f(x)` pour ces `x` ? » | `axle_profile entry:f` (dynamique) | un **point d'entrée exécutable** |

Le second se heurte à une convention : le point d'entrée est reconnu **par son nom**
(`is_program_entry`, lue en un seul endroit) et `main_present` exige un `main` libre et
non natif. Une fonction isolée n'est donc pas lançable telle quelle.

**Solution : un harnais généré.** L'outil construit une unité = le source de l'utilisateur
**sans `main`** + une fonction `main` générée, en texte `.axle`, qui construit les entrées et
appelle `entry`. Le harnais passe par le chemin `inline` existant : il est type-vérifié par le
compilateur, donc une entrée mal générée est un diagnostic, pas un crash.

```text
// généré — la valeur de n arrive par argv, une exécution par taille
fn main() : i32 {
    let n = argInt(0);
    let a = genArray<i64>(n, Pattern.Reverse);   // construit une entrée de n éléments
    entry(a);                                    // l'appel mesuré
    return 0;
}
```

Si le source contient déjà un `main`, l'outil refuse avec la consigne (`E_ENTRY_CONFLICT` :
« retire ou renomme `main`, ou passe `entry` »). La composition au niveau de l'AST (retirer le
`main` d'un `Program`, y ajouter le harnais) est la forme propre ; elle demande une porte que
le pipeline n'expose pas aujourd'hui. **Décision ouverte** (06).

## 2. Les générateurs, dirigés par les types

Les types des paramètres sont dans le HIR. Un générateur par type, avec des **motifs** qui
déclenchent des pires cas différents :

| Type | Tailles | Motifs |
|---|---|---|
| entier | `0, 1, 2, −1, MAX, MIN, 2ᵏ, 2ᵏ±1` | — |
| booléen | `false, true` | — |
| `T[]` (tableau) | échelle `0,1,2,4,…,2ᵏ` | zéros, constant, croissant, décroissant, alterné, aléatoire à graine, tous égaux sauf un |
| `string` | échelle de longueurs | vide, ASCII, répété, UTF-8 multi-octets |
| classe / struct | construit par son constructeur avec des arguments générés | — |
| collection (`ArrayList<T>`, `HashMap<K,V>`) | échelle de tailles | clés distinctes, **clés qui entrent en collision**, ordre d'insertion croissant / décroissant |
| `Shared<T>` | un graphe de `k` nœuds | chaîne, étoile, cycle (pour §486) |

L'**échappatoire** : `gen: { "xs": "buildMyInput(n)" }`, une expression Axle qui est
simplement insérée dans le harnais. Elle sert à tout ce que le générateur ne sait pas
construire et reste type-vérifiée par le compilateur.

Le **fuzzer d'octets** existant (`axle_fuzz`) est un autre outil : il cherche des plantages.
Celui-ci cherche des **coûts**, et ses entrées sont typées, pas des octets.

## 3. Le balayage de tailles

- **Échelle** : `0, 1, 2, 4, 8, …` jusqu'à `to`, bornée par les plafonds ; `steps` limite le
  nombre de points (10 par défaut).
- **Un processus par taille.** Le pic mémoire d'un processus est le sien ; le partager
  mélangerait les tailles. Le coût de lancement est négligeable devant un programme qui
  alloue des mégaoctets.
- **Une exécution par point** pour les métriques logiques (identiques à chaque fois, pour un
  seul thread) ; **trois** pour le temps mural, médiane ± dispersion.
- **Ajustement**, sur les métriques logiques uniquement :
  - pente log-log entre points consécutifs, classée constante (≈0), linéaire (≈1),
    quadratique (≈2), ou « entre 1 et 1.3, rapport à `n log n` » ;
  - ajustement affine par moindres carrés : `a·n + b`, avec son **résidu**. Un résidu nul sur
    tous les points est dit « exact » (logiquement une identité, pas une statistique) ;
  - toujours `empirical_estimate`, avec la plage de `n` où l'ajustement a été fait. Jamais un
    Big-O affirmé.
- **Comparaison à la plage statique** : si `axle_cost` a une borne en `n`, elle est évaluée à
  chaque point et la colonne `✓` / `✗` dit si le mesuré est dedans, avec la **serrure**
  `hi / mesuré`.

## 4. La recherche du pire cas

Le balayage donne la courbe d'**une** famille d'entrées. Le pire cas dépend des valeurs
(ordre, doublons, collisions). Cible : trouver l'entrée qui **maximise un coût** (pic mémoire
ou travail) dans un budget d'exécutions.

- **Rétroaction** : les compteurs de nœud de M4. Une entrée est gardée si elle augmente le
  maximum d'un compteur (la technique est celle des fuzzers de performance : la couverture
  d'arêtes est remplacée par le *maximum de visites*).
- **Mutation** : sur les paramètres des générateurs (taille, motif, graine, valeurs
  limites), pas sur des octets.
- **Budget** : `runs` (50 par défaut), `timeout_ms` par exécution, plafond mémoire.
- **Sortie** : la meilleure entrée (la graine et le motif qui la reproduisent), son profil
  complet, et la **marge** : `mesuré_pire / borne_statique_hi`. Une marge proche de 1 dit que
  l'analyse est serrée ; proche de 0, qu'elle est large ou que la recherche a manqué le pire.

## 5. Les plafonds : non négociables

Un balayage pousse les tailles jusqu'à ce qu'un programme explose, et la machine de
développement ne doit pas en souffrir (un `-j24` non borné l'a déjà gelée). `axle_run` impose
déjà un délai et un plafond de sortie ; il n'y a **pas** de plafond mémoire.

| Plafond | Mécanisme | Résultat quand atteint |
|---|---|---|
| mémoire (committée) | Windows : objet Job avec `JOB_OBJECT_LIMIT_JOB_MEMORY` ; Linux : `RLIMIT_AS` / cgroup si disponible | `capped: memory` ; la mesure est une **borne basse** (`verdict: degraded`) |
| temps | existant (`timeout_ms`) | `capped: time` |
| sortie | existant (256 KiB) | `truncated` |
| processus | le Job tue l'arbre entier à la fermeture | — |

Le défaut du plafond mémoire est volontairement bas (1 GiB) ; l'augmenter est un choix
explicite de l'appelant. Le script `cargo-capped` du dépôt est l'implémentation de référence
côté Windows.

## 6. L'oracle : l'une des deux sources a tort

C'est le mécanisme qui rend le tout digne de confiance. Pour une exécution `e` :

```text
 statique  [lo, hi]  contient  mesuré(e)        sinon : analyse non sûre, ou mesure qui oublie
 résidu    = mesuré − (prédit par les sites)    = ce qui n'est pas expliqué :
                                                  fuite, porte de la staticlib, ou LLVM
```

### Les gardes (chacune doit avoir été vue rouge sans le correctif)

1. **Confinement sur le corpus marqué.** Les échantillons `// ALLOC_BALANCED` (plancher de 90,
   déjà balayés par `alloc_balanced.rs`) sont compilés **à `-O0`**, mesurés par le profileur,
   et la plage statique de `alloué` et de `retenu` doit contenir la mesure. La machinerie de
   compilation-puis-exécution du test existe : la garde ajoute une comparaison, pas un
   harnais.
2. **Non-vacuité.** Une analyse qui répond `[0, +∞)` est sûre et inutile. Le balayage exige
   qu'une **part plancher** des échantillons ait des bornes finies, et qu'une borne dont la
   serrure `hi / mesuré` dépasse un seuil soit comptée. Le plancher est un cliquet : il ne
   baisse que par décision écrite (même forme que `MARKED_FLOOR`).
3. **Mutation de l'analyse.** On casse volontairement une règle (retirer le facteur de
   boucle, oublier l'en-tête de `Shared`) : la garde de confinement doit passer au rouge.
   Sans cela, un oracle qui ne rejette rien est de la décoration.
4. **Invariance sous l'optimiseur.** Les hooks précèdent LLVM : `calls` doit être **égal** à
   `-O0` et `-O3`, et `alloc_bytes` aussi **sauf** les paires que LLVM retire. Toute
   différence de `calls` est un défaut de l'instrumentation ; la différence d'allocations est
   le gain de LLVM, qu'on rapporte.
5. **Vérité des fuites.** Pour chaque échantillon marqué équilibré, la liste `leak` du
   profil est vide ; pour un échantillon qui fuit par construction, elle contient le site
   attendu avec sa pile.

### Ce qui n'est pas un verdict

- Un écart n'est jamais attribué à du « bruit » avant d'avoir regardé les trois causes
  (fuite, porte non comptée, LLVM). Le rapport les liste dans cet ordre.
- Un programme à plusieurs threads n'entre dans l'oracle que sur ses totaux.

## 7. Exemple : un corps, deux sources, un accord

```text
axle_profile entry:parseRows gen:{rows: "Reverse"} sweep n=1024..65536 + axle_cost fn:parseRows
 n       mesuré alloc_B     statique [lo, hi]            ✓    serrure    résidu
 1 024        32 784        [ 16 400 , 32 784 ]          ✓    1.00 (=hi) 0
 8 192       262 160        [131 088 , 262 160 ]         ✓    1.00       0
 fuite       0 octets       retenu statique [0, 8·n]     ✓    —          la plage garde 8·n : binding `tmp` L31, preuve refusée
 → la borne haute est atteinte : l'analyse est serrée sur l'allocation, large sur la rétention.
```
