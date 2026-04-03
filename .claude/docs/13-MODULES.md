# 06 — Modules, Imports et Interopérabilité

> **Résumé** : Nexus supporte l'import compilé (.so/.dll), l'import interprété (.nex avec JIT), le chargement dynamique de plugins, FFI C, et l'interop bidirectionnelle avec Node.js.

---

## 1. Import Standard

```nexus
// Import depuis la stdlib
import { ArrayList, HashMap } from "std/collections";
import { Thread, Channel, Mutex } from "std/thread";
import { malloc, free } from "std/memory";

// Import depuis un fichier local
import { UserService } from "./services";

// Import depuis un module compilé (.so/.dll)
import { processFast } from "./fast.so";

// Export
export function myFunction() : void { }
export { addUser, getUser };
```

---

## 2. Import de Fichiers Non-Compilés (.nex)

Nexus supporte deux modes d'import pour les fichiers `.nex` :

### Import statique (JIT à la première exécution)

```nexus
import { processJIT } from "./dev.nex";  // Compilé JIT à la demande
```

### Import dynamique (runtime)

```nexus
import { loadScript } from "std/runtime";

var plugin = loadScript("./plugins/analytics.nex");
var result = plugin.call("analyzeUsers", [users]);
```

### Performance des modes

| Mode | Première exécution | Exécutions suivantes | RAM overhead |
|------|-------------------|---------------------|--------------|
| Compilé (.so) | 0.5ms (load) | 0ns | 0 MB |
| JIT (.nex) | 50ms (parse+compile) | 0ns | 5 MB |
| Interprété (.nex) | 10ms (parse) | +20-50% plus lent | 2 MB |

### Hot-reload (développement)

```nexus
function main() : void {
    while (running) {
        var plugin = loadScript("./plugin.nex");  // Recharge si modifié
        plugin.call("update");
        sleep(1000);
    }
}
```

---

## 3. Chargement Dynamique de Bibliothèques

```nexus
import { loadLibrary } from "std/ffi";

var lib = loadLibrary("./plugin.so");
var func = lib.getFunction("process");
var result = func(data);
```

Même mécanisme que C++ (dlopen/LoadLibrary), ABI C-compatible.

---

## 4. FFI — Interop C

### Exporter avec ABI C

```nexus
export "C" function add(a: i64, b: i64) : i64 {
    return a + b;
}

export "C" function fibonacci(n: i64) : i64 {
    if (n <= 1) return n;
    return fibonacci(n - 1) + fibonacci(n - 2);
}
```

### Compiler en bibliothèque partagée

```bash
nexus build math.nx --shared -o libmath.so
```

---

## 5. Interop Node.js

### Créer un module Node.js natif

```nexus
// math.nx
@NodeExport
function processData(data: ArrayList<i32>) : i32 {
    mut sum: i32 = 0;
    for (var val of data) { sum += val; }
    return sum;
}

@NodeExport
function fetchUser(id: i64) : User {
    return db.query("SELECT * FROM users WHERE id = ?", [id]);
}
```

```bash
nexus build math.nx --node-bridge -o math.node
# Génère : math.node (binary) + math.d.ts (TypeScript defs) + math.js (wrapper)
```

### Utiliser depuis Node.js

```javascript
const nexus = require('./math.node');

console.log(nexus.processData([1, 2, 3]));  // Type-safe
const user = nexus.fetchUser(123);  // Bloquant côté Nexus
```

### Cas d'usage : accélérer les parties critiques

```javascript
// Fibonacci(40) : 1500ms en JS → 50ms en Nexus (30x plus rapide)
const nexus = require('./math.node');
nexus.fibonacci(40);
```

---

## 6. Migration depuis Node.js

### Conversion automatique (85% du code)

```bash
nexus migrate analyze ./my-node-project

# Rapport :
#   ✅ 85% convertible automatiquement
#   ⚠️  12% nécessite ajustements
#   ❌ 3% nécessite réimplémentation

nexus migrate convert ./my-node-project ./nexus-project
```

### Mapping des bibliothèques

| Lib Node.js | Équivalent Nexus | Effort |
|-------------|-----------------|--------|
| express | std/http | Facile |
| lodash | std/collections | Facile |
| moment | std/datetime | Facile |
| uuid | std/crypto | Très facile |
| bcrypt | std/crypto | Moyen (réécrire) |
| sharp (images) | FFI libvips ou réécrire | Difficile |
| sqlite3 | std/database | Natif |

---

## 7. Migration depuis Java

### Compatibilité

| Type de code Java | Conversion | Difficulté |
|-------------------|-----------|------------|
| Logique pure | ✅ Automatique | Facile |
| Collections | ✅ Direct | Facile |
| Streams | ✅ → Iterators | Moyen |
| Threading | ✅ → Channels | Moyen |
| Annotations | ✅ Support | Facile |
| Generics | ✅ Support | Moyen |
| Reflection | ⚠️ Limité | Difficile |
| Unsafe | ⚠️ → Pointeurs natifs | Moyen |

### Outil de migration

```bash
nexus-java-migrate analyze ./java-project
nexus-java-migrate convert ./java-project ./nexus-project
```

### Alternatives à la Reflection Java

```nexus
// Option 1 : Codegen (compile-time) — RECOMMANDÉ
@AutoMapper
struct User {
    id: i64,
    name: string,
}
// Le compilateur génère fromMap() et toMap() automatiquement

// Option 2 : Reflection limitée (opt-in)
@Reflectable
struct User { ... }
var fields = reflect.fields(User);

// Option 3 : Macros (meilleure performance)
var user = map_to_bean!(User, data);  // Expansion compile-time
```
