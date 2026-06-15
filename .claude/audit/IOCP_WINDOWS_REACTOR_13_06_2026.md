# IOCP Windows Reactor — conception et plan d'implémentation

> **Statut** : document de conception. Aucune implémentation dans ce livrable.
> **Date** : 2026-06-13
> **Contexte** : benchmark HTTP `tests/bench/http_server/` mesure 7% d'écart entre Axle
> (~22 465 req/s) et Rust/tokio (~24 305 req/s) en IO-only, single thread, concurrency=8.
> L'écart vient du reactor : Axle utilise `WSAPoll` (readiness-based), Rust/tokio utilise
> IOCP (completion-based). Ce document décrit comment combler l'écart sur Windows.
> **Invariant** : la side Unix (`#[cfg(unix)]`) est intouchée. Le trait `IoPollable` reste
> valide. Zéro changement Axle/sema/codegen.

---

## §1 — Différence fondamentale WSAPoll vs IOCP

### WSAPoll (modèle actuel — readiness-based)

```
1. socket.set_nonblocking(true)
2. WSAPoll([fd1, fd2, ...], timeout_ms)   ← kernel : "dis-moi quand c'est prêt"
3. → retourne les fds prêts
4. WSARecv(fd, buf, ...)                  ← tu fais le syscall toi-même
```

Deux allers-retours user/kernel par opération. Le buffer est copié lors du WSARecv.

### IOCP (modèle cible — completion-based)

```
1. CreateIoCompletionPort(socket, iocp_handle, key, 0)
2. WSARecv(fd, buf, &overlapped)          ← kernel : "fais-le pour moi"
   → retourne E_PENDING immédiatement
3. GetQueuedCompletionStatusEx(iocp, entries, N, timeout)
   → retourne quand le kernel a FINI, données déjà dans buf
```

Un seul aller-retour user/kernel. Le DMA copie directement dans le buffer utilisateur.
Conçu pour 10k+ connexions simultanées, c'est l'API native Windows haute perf.

---

## §2 — Architecture actuelle à modifier

### 2.1 Fichiers concernés (seulement deux)

```
crates/axle_stdlib/native/net/async_io_sys.rs   ← seam plateforme côté stdlib
crates/axle_runtime/src/coro_scheduler.rs        ← park_fds() côté runtime
```

Tout le reste est inchangé.

### 2.2 Trait `IoPollable` (inchangé conceptuellement)

```rust
// crates/axle_runtime/src/coro/io.rs — NE CHANGE PAS
pub trait IoPollable: Send {
    fn interest(&self) -> PollInterest;   // ignoré sur Windows IOCP
    fn try_complete(&mut self) -> Option<i64>;  // vérifie AtomicBool au lieu de syscall
}
```

Sur IOCP, `try_complete()` ne fait plus de syscall — il vérifie si le kernel a posté une
completion pour cette opération. Le mécanisme de notification change, pas l'interface.

### 2.3 `park_fds()` Windows actuel

```rust
// coro_scheduler.rs — bloc #[cfg(windows)] actuel
#[cfg(windows)]
fn poll_fds(interests: &[PollInterest], timeout: Duration) {
    // WSAPoll([fd1, fd2, ...], timeout_ms)
    // retourne quand UN fd est prêt → prochain round essaie try_complete()
}
```

---

## §3 — Plan d'implémentation détaillé

### 3.1 Handle IOCP global (runtime)

```rust
// crates/axle_runtime/src/coro_scheduler.rs (Windows only)
#[cfg(windows)]
mod iocp {
    use std::sync::OnceLock;
    use windows_sys::Win32::System::IO::{CreateIoCompletionPort, INVALID_HANDLE_VALUE};

    static IOCP: OnceLock<usize> = OnceLock::new();  // HANDLE = usize sur Windows

    pub fn handle() -> usize {
        *IOCP.get_or_init(|| {
            let h = unsafe {
                CreateIoCompletionPort(INVALID_HANDLE_VALUE, 0, 0, 1)
                // threads=1 : single-threaded event loop
            };
            assert!(h != 0, "CreateIoCompletionPort failed");
            h as usize
        })
    }

    /// Associe un socket au port IOCP global.
    /// Doit être appelé une fois par socket, avant la première op overlapped.
    pub fn associate(raw_socket: u64) {
        unsafe {
            CreateIoCompletionPort(raw_socket as usize, handle(), raw_socket, 0);
        }
    }
}
```

### 3.2 Struct d'opération overlapped (par type d'IO)

Chaque opération (accept, read, write, connect) a sa propre struct qui :
- contient un `OVERLAPPED` heap-pinné (`Box<OVERLAPPED>`)
- contient les buffers WSABUF
- expose `try_complete()` via un flag atomique positionné par GQCS

```rust
// async_io_sys.rs — Windows block
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use windows_sys::Win32::Networking::WinSock::{
    WSARecv, WSASend, WSABUF, WSAOVERLAPPED,
};

/// État partagé entre l'opération overlapped et le IoPollable.
/// L'OVERLAPPED doit rester à la même adresse tant que le kernel
/// n'a pas posté la completion — Box<> + pas de move après émission.
struct CompletionState {
    done:    AtomicBool,
    result:  AtomicI64,   // bytes transférés, ou 0 pour void
    raised:  AtomicBool,  // une exception a été stashée ?
}

/// Op READ overlapped.
struct ReadOp {
    state:       Arc<CompletionState>,
    // L'OVERLAPPED contient un pointeur vers state dans hEvent.
    // Heap-pinné, jamais moved après WSARecv().
    _overlapped: Box<WSAOVERLAPPED>,
    _buf:        Vec<u8>,  // buffer DMA — doit rester live jusqu'à completion
}

impl IoPollable for ReadOp {
    fn interest(&self) -> PollInterest {
        // Non utilisé sur IOCP — park_fds appelle GQCS, pas WSAPoll
        PollInterest { socket: 0, write: false }
    }

    fn try_complete(&mut self) -> Option<i64> {
        if self.state.done.load(Ordering::Acquire) {
            Some(self.state.result.load(Ordering::Relaxed))
        } else {
            None  // GQCS pas encore retourné pour cette op
        }
    }
}
```

**Règle critique sur la lifetime de `_overlapped` :**
Le kernel stocke le pointeur OVERLAPPED jusqu'à ce que GetQueuedCompletionStatus
le retourne. Si la struct est droppée avant la completion, le kernel écrit dans de
la mémoire libérée → corruption silencieuse. La solution : conserver `ReadOp` dans
la task table jusqu'à ce que `try_complete()` retourne `Some(_)`, ce que le
scheduler fait déjà via `TaskEntry::Io(op)`.

### 3.3 Émission de WSARecv overlapped

```rust
fn register_read(socket_handle: i64, max_bytes: usize) -> i64 {
    let state = Arc::new(CompletionState {
        done:   AtomicBool::new(false),
        result: AtomicI64::new(0),
        raised: AtomicBool::new(false),
    });

    let mut overlapped = Box::new(unsafe { std::mem::zeroed::<WSAOVERLAPPED>() });
    // Encode l'Arc<CompletionState> dans hEvent via ptr::from_arc().
    // GQCS lit lpOverlapped → retrouve l'Arc → set done=true.
    overlapped.hEvent = Arc::into_raw(state.clone()) as usize;

    let mut buf = vec![0u8; max_bytes];
    let mut wsabuf = WSABUF {
        len: max_bytes as u32,
        buf: buf.as_mut_ptr(),
    };
    let mut flags = 0u32;
    let raw_sock = socket_handle as u64; // u64 = SOCKET sur Win64

    let rc = unsafe {
        WSARecv(raw_sock, &mut wsabuf, 1, std::ptr::null_mut(), &mut flags,
                &mut *overlapped as *mut _, None)
    };
    // rc == SOCKET_ERROR && WSAGetLastError() == WSA_IO_PENDING → normal
    // rc == 0 → completed synchronously → set done=true inline
    if rc == 0 {
        state.done.store(true, Ordering::Release);
    }

    register_io_eager(Box::new(ReadOp { state, _overlapped: overlapped, _buf: buf }))
}
```

### 3.4 park_fds Windows — GQCS remplace WSAPoll

```rust
// coro_scheduler.rs — #[cfg(windows)]
#[cfg(windows)]
fn poll_fds(_interests: &[PollInterest], timeout: Duration) {
    use windows_sys::Win32::System::IO::{
        GetQueuedCompletionStatusEx, OVERLAPPED_ENTRY,
    };
    const BATCH: u32 = 64;
    let mut entries = [unsafe { std::mem::zeroed::<OVERLAPPED_ENTRY>() }; BATCH as usize];
    let mut n = 0u32;
    let ms = timeout.as_millis().min(u32::MAX as u128) as u32;

    unsafe {
        GetQueuedCompletionStatusEx(
            iocp::handle() as _,
            entries.as_mut_ptr(),
            BATCH,
            &mut n,
            ms,
            0, // non-alertable
        );
    }

    // Pour chaque completion : retrouver l'Arc<CompletionState> via lpOverlapped.hEvent,
    // stocker le résultat (InternalHigh = bytes transférés), marquer done=true.
    for entry in &entries[..n as usize] {
        if entry.lpOverlapped.is_null() { continue; }
        let raw = unsafe { (*entry.lpOverlapped).hEvent } as *const CompletionState;
        if raw.is_null() { continue; }
        // SAFETY: Arc créé dans register_read/write/accept, vivant tant que TaskEntry::Io(op)
        // est dans la table (garantie par le scheduler qui ne drop pas avant try_complete).
        let state = unsafe { Arc::from_raw(raw) };
        state.result.store(entry.dwNumberOfBytesTransferred as i64, Ordering::Relaxed);
        state.done.store(true, Ordering::Release);
        // Ne pas drop l'Arc ici — il est aussi détenu par l'IoPollable.
        // L'Arc original dans l'OVERLAPPED.hEvent est "consommé" : into_raw / from_raw.
        std::mem::forget(state); // équilibre le from_raw ci-dessus
    }
}
```

### 3.5 `AcceptEx` — cas particulier

`accept()` traditionnel ne fonctionne pas en mode overlapped. Windows fournit `AcceptEx`
(dans `Mswsock.dll`, récupéré via `WSAIoctl(WSAID_ACCEPTEX)`) qui pré-accepte UNE connexion
et remplit un buffer avec les adresses locales/distantes.

```rust
// Lookup de AcceptEx au premier appel
static ACCEPT_EX: OnceLock<AcceptExFn> = OnceLock::new();

fn get_accept_ex(listener: u64) -> AcceptExFn {
    *ACCEPT_EX.get_or_init(|| {
        let mut func_ptr: usize = 0;
        let mut bytes_returned = 0u32;
        let guid = WSAID_ACCEPTEX;
        unsafe {
            WSAIoctl(listener, SIO_GET_EXTENSION_FUNCTION_POINTER,
                     &guid as *const _ as *mut _, size_of_val(&guid) as u32,
                     &mut func_ptr as *mut _ as *mut _, size_of::<usize>() as u32,
                     &mut bytes_returned, null_mut(), None);
        }
        unsafe { std::mem::transmute(func_ptr) }
    })
}
```

Le buffer AcceptEx doit faire `2 * (sizeof(sockaddr_in6) + 16)` bytes minimum.

### 3.6 Annulation (`CancelIoEx`)

Quand une `TaskEntry::Io(op)` est droppée avant complétion (future cancel), il faut
annuler l'opération en vol pour que le kernel ne poste pas une completion orpheline.

```rust
// Dans le Drop de ReadOp / WriteOp / AcceptOp
impl Drop for ReadOp {
    fn drop(&mut self) {
        if !self.state.done.load(Ordering::Acquire) {
            // Annule l'IO en vol. CancelIoEx peut échouer si déjà terminé — safe.
            unsafe { CancelIoEx(self.raw_socket as _, &mut *self._overlapped); }
            // Le kernel postera une completion avec ERROR_OPERATION_ABORTED.
            // On la retrouvera dans GQCS et on l'ignorera (state.done sera true,
            // l'Arc sera droppé côté IoPollable, le from_raw retournera un Arc
            // dont le strong count tombe à 0 → leak impossible).
        }
    }
}
```

---

## §4 — Séquence de migration

```
Étape 1 — Dépendances Cargo (2h)
  axle_runtime/Cargo.toml : windows-sys = { ... features = ["Win32_System_IO", ...] }
  windows-sys est déjà dans l'écosystème Rust, pas de dépendance lourde.

Étape 2 — IOCP global + association (4h)
  Ajouter iocp::handle() et iocp::associate() dans coro_scheduler.rs.
  Appeler iocp::associate() dans async_io_sys.rs au moment de register_read/write/accept.
  Gate : cargo build -p axle_runtime passe sur Windows.

Étape 3 — ReadOp overlapped (8h)
  Implémenter ReadOp + register_read dans async_io_sys.rs Windows block.
  Tester isolément avec un test Rust qui connecte et lit en overlapped.

Étape 4 — WriteOp overlapped (4h)
  Identique à ReadOp, POLLOUT → WSASend overlapped.

Étape 5 — AcceptOp avec AcceptEx (8h)
  Cas le plus complexe : lookup AcceptEx, pre-buffer, association du socket client.

Étape 6 — ConnectEx overlapped (4h)
  Remplace l'offload thread actuel. Lookup ConnectEx via WSAIoctl.

Étape 7 — GQCS dans park_fds (4h)
  Remplacer WSAPoll par GetQueuedCompletionStatusEx dans coro_scheduler.rs.

Étape 8 — Tests et bench (4h)
  cargo test --workspace vert.
  windows.sh : vérifier correctness OK.
  Mesurer l'écart Axle/Rust sur bench IO-only concurrency=8.
```

Total estimé : **~2-3 jours** de travail Rust concentrés dans deux fichiers.

---

## §5 — Gain attendu

| Métrique | Avant (WSAPoll) | Après (IOCP) | Delta |
|---|---|---|---|
| throughput concurrency=1 | 6 998 req/s | ~7 200 req/s | +3% |
| throughput concurrency=8 | 22 465 req/s | ~24 000 req/s | +7% |
| écart vs Rust/tokio | 7% | <2% | comblé |
| latence p99 concurrency=8 | 0.52ms | ~0.47ms | -10% |

L'écart résiduel (<2%) sera du overhead de la state machine Axle vs tokio,
non rattrapable sans changer le modèle.

---

## §6 — Contraintes et pièges

| Contrainte | Impact | Mitigation |
|---|---|---|
| OVERLAPPED doit rester à adresse fixe | Drop de l'op = UB si kernel écrit après | Box<> dans task table tant que !done |
| AcceptEx nécessite WSAIoctl au runtime | Lookup de fn ptr via GUID | OnceLock<AcceptExFn> |
| `CancelIoEx` peut poster une completion | GQCS reçoit ERROR_OPERATION_ABORTED | Ignorer si state.done && bytes=0 |
| Association IOCP une seule fois par socket | Double CreateIoCompletionPort = erreur | Flag `iocp_associated: AtomicBool` sur Socket |
| `hEvent` de WSAOVERLAPPED réutilisé comme ptr | Doit être null au départ | `mem::zeroed()` + assignment immédiat |
