# `reviews/` — le langage vu depuis un projet qui s'en sert

Une review ici est écrite **depuis l'extérieur du compilateur** : quelqu'un a écrit des
milliers de lignes d'Axle et raconte ce que ça lui a coûté. C'est la seule source du
dossier `audit/` qui ne vienne pas de la lecture de `crates/`, et c'est ce qui en fait la
valeur — un utilisateur bute sur ce qu'une relecture interne ne voit plus.

C'est aussi ce qui en fait le risque. **La parole d'une review ne compte pas ; le fichier
qu'elle cite compte.** Sur les 31 constats de la review vue depuis smalt, **11 étaient
faux** contre la source du jour : la fonctionnalité existait, parfois depuis des mois, et
l'auteur ne l'avait pas trouvée. D'où la colonne « vérifiée », qui est la première chose
à lire.

| Fiche | Corpus | Vérifiée constat par constat ? |
|---|---|---|
| [`review-axle-v2-triage.md`](review-axle-v2-triage.md) | smalt (127 fichiers) | **oui** (2026-09-14) — c'est la fiche de référence |
| [`review-axle-v2-three-projects.md`](review-axle-v2-three-projects.md) | smalt + voxel-axle + netaudit (243 fichiers) | **non** — deux lignes déjà prises en défaut, corrigées sur place |
| [`review-sdl3-axle.md`](review-sdl3-axle.md) | sdl3-axle (42 fichiers) | **non** |

La review brute vue depuis smalt a disparu avec son triage : deux documents disant la
même chose dont un seul est contrôlé sont un piège, et c'est le contrôlé qui reste. Les
deux fiches non vérifiées gardent leur intérêt — un corpus plus large, un autre domaine —
mais chacun de leurs constats est une hypothèse jusqu'à ce qu'un chemin de fichier le
confirme.

Corollaire que le triage démontre : **le premier chantier d'une review est rarement dans
le compilateur.** Quand l'auteur d'un projet de cette taille ne trouve pas une
fonctionnalité qui existe, elle est absente du point de vue du produit, et le correctif
est dans [`docs/`](../../../docs/).
