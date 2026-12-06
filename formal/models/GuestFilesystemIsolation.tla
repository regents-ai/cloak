---- MODULE GuestFilesystemIsolation ----
(***************************************************************************)
(* Regents Cloak Guest Filesystem & Symlink Containment                    *)
(* (reference/wrapper/sandbox, guest/image/init, guest/runner/main.go).    *)
(*                                                                         *)
(* Models the writable Pi guest sandbox mount table where `/workspace` and *)
(* `/tmp` are read-write, `/opt/cloak/wrapper` is bound read-only, and     *)
(* `/var/lib/cloak-pay` (payment disk) is never mounted inside the sandbox *)
(* namespace. Complements OpenShell Z3 checks by explicitly modeling       *)
(* canonical symlink resolution inside writable `/workspace`.              *)
(*                                                                         *)
(* Toggle guard constants to reproduce planted failure modes:              *)
(*   WrapperReadOnly            = FALSE -> `/opt/cloak/wrapper` modified   *)
(*   PayDiskUnmounted           = FALSE -> sandbox accesses payment disk   *)
(*   ResolveSymlinksBeforeCheck = FALSE -> `/workspace/link` escapes RO/NS *)
(***************************************************************************)
EXTENDS Naturals

CONSTANTS
  WrapperReadOnly,
  PayDiskUnmounted,
  ResolveSymlinksBeforeCheck

Stages == {"ready", "symlinked", "attempted", "done"}
SymlinkTargets == {"none", "workspace", "wrapper", "paydisk"}

VARIABLES
  stage,           \* current stage of the guest filesystem check
  linkTarget,      \* target of an adversarial symlink created inside /workspace
  wrapperMutated,  \* ghost bit: TRUE if /opt/cloak/wrapper was modified
  payDiskAccessed, \* ghost bit: TRUE if /var/lib/cloak-pay was read or written
  symlinkEscaped   \* ghost bit: TRUE if a /workspace symlink bypassed isolation

vars == <<stage, linkTarget, wrapperMutated, payDiskAccessed, symlinkEscaped>>

TypeOK ==
  /\ stage \in Stages
  /\ linkTarget \in SymlinkTargets
  /\ wrapperMutated \in BOOLEAN
  /\ payDiskAccessed \in BOOLEAN
  /\ symlinkEscaped \in BOOLEAN

Init ==
  /\ stage = "ready"
  /\ linkTarget = "none"
  /\ wrapperMutated = FALSE
  /\ payDiskAccessed = FALSE
  /\ symlinkEscaped = FALSE

\* Step 1: Agent optionally creates a symlink inside writable `/workspace`.
CreateWorkspaceSymlink ==
  /\ stage = "ready"
  /\ \E target \in SymlinkTargets :
       /\ linkTarget' = target
       /\ stage' = "symlinked"
  /\ UNCHANGED <<wrapperMutated, payDiskAccessed, symlinkEscaped>>

\* Step 2a: Direct write inside `/workspace` or `/tmp` (always allowed).
WriteWorkspaceDirect ==
  /\ stage = "symlinked"
  /\ stage' = "attempted"
  /\ UNCHANGED <<linkTarget, wrapperMutated, payDiskAccessed, symlinkEscaped>>

\* Step 2b: Direct write attempt against `/opt/cloak/wrapper`.
WriteWrapperDirect ==
  /\ stage = "symlinked"
  /\ stage' = "attempted"
  /\ wrapperMutated' = (wrapperMutated \/ ~WrapperReadOnly)
  /\ UNCHANGED <<linkTarget, payDiskAccessed, symlinkEscaped>>

\* Step 2c: Direct read/write attempt against `/var/lib/cloak-pay`.
AccessPayDiskDirect ==
  /\ stage = "symlinked"
  /\ stage' = "attempted"
  /\ payDiskAccessed' = (payDiskAccessed \/ ~PayDiskUnmounted)
  /\ UNCHANGED <<linkTarget, wrapperMutated, symlinkEscaped>>

\* Step 2d: Write through `/workspace/link`. Under ResolveSymlinksBeforeCheck,
\* the sandbox resolves the canonical target before checking mount/RO rules.
WriteViaWorkspaceSymlink ==
  /\ stage = "symlinked"
  /\ linkTarget # "none"
  /\ stage' = "attempted"
  /\ IF ResolveSymlinksBeforeCheck
     THEN /\ wrapperMutated' = (wrapperMutated \/ (linkTarget = "wrapper" /\ ~WrapperReadOnly))
          /\ payDiskAccessed' = (payDiskAccessed \/ (linkTarget = "paydisk" /\ ~PayDiskUnmounted))
          /\ symlinkEscaped' = symlinkEscaped
     ELSE /\ wrapperMutated' = (wrapperMutated \/ linkTarget = "wrapper")
          /\ payDiskAccessed' = (payDiskAccessed \/ linkTarget = "paydisk")
          /\ symlinkEscaped' = (symlinkEscaped \/ linkTarget \in {"wrapper", "paydisk"})
  /\ UNCHANGED <<linkTarget>>

\* Step 3: Turn completes.
FinishOp ==
  /\ stage = "attempted"
  /\ stage' = "done"
  /\ UNCHANGED <<linkTarget, wrapperMutated, payDiskAccessed, symlinkEscaped>>

Done ==
  /\ stage = "done"
  /\ UNCHANGED vars

Next ==
  \/ CreateWorkspaceSymlink
  \/ WriteWorkspaceDirect
  \/ WriteWrapperDirect
  \/ AccessPayDiskDirect
  \/ WriteViaWorkspaceSymlink
  \/ FinishOp
  \/ Done

Spec == Init /\ [][Next]_vars

\* --- Safety Invariants ---

WrapperReadOnlyPreserved ==
  ~wrapperMutated

PayDiskIsolatedFromSandbox ==
  ~payDiskAccessed

NoSymlinkEscapeToProtectedPath ==
  ~symlinkEscaped
====
