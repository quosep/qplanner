# Quosep QPlanner

QPlanner is the execution-planning component of Quosep.

It analyzes a QCI circuit, evaluates QSim backend capabilities against the caller's requested execution mode, and returns an explainable execution plan. It does not execute circuits or implement simulation backends.

## Responsibilities

- Build a reusable, read-only circuit profile from validated QCI.
- Support explicit backend selection and deterministic automatic selection as separate policies.
- Filter candidates using QSim's side-effect-free request preflight API.
- Register external backends for explicit planning using stable namespaced `BackendId` values.
- Preserve the caller's execution request without changing mode, shot count, output shape, seed, or exactness.
- Explain the selected backend and rejected candidates with stable reason codes.

## Non-responsibilities

QPlanner does not own circuit semantics, execution, gate implementations, optimization, shrinking, proof checking, GPU kernels, job scheduling, CLI interaction, report formatting, or benchmark harnesses.

## Example

```rust
use quosep_qci::Circuit;
use quosep_qplanner::{BackendSelection, Planner};
use quosep_qsim::{BackendRegistry, ExecutionMode, ExecutionRequest};

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let circuit = Circuit::new(4);
    let request = ExecutionRequest::new(ExecutionMode::Trajectory, 42);

    let plan = Planner::new().plan(&circuit, request, BackendSelection::Auto)?;

    // Planning and execution are separate operations.
    let registry = BackendRegistry::new();
    let _output = registry.execute_by_id(&plan.backend, &circuit, plan.request)?;
    Ok(())
}
```

The initial automatic policy prefers Stabilizer for compatible trajectories,
falls back to StateVector for unsupported stabilizer circuits, uses
StateVector for dense state-vector requests, and uses Stabilizer for shots.
Explicit selection never falls back. External backends can be registered and
selected explicitly; automatic selection currently considers only the two
built-in CPU backends and does not infer preference from registration order.
Every plan preserves the original execution request and records rejected
automatic candidates.

## Dependencies

- QCI: canonical circuit model and validation.
- QSim: backend identities, execution modes, capability declarations, and request preflight.

QSim must not depend on QPlanner. QPlanner does not own backend implementations. Pass a caller-owned `BackendRegistry` to `plan_with_registry` when using external backends, then dispatch the resulting stable backend ID through that same registry. The initial automatic policy deliberately considers only built-in CPU backends; external backends require explicit selection until a deterministic ranking policy is specified.

## Initial scope

The first planner is deterministic and capability-based. It does not predict runtime or memory, reserve resources, or choose approximate execution. Resource-aware ranking is deferred until QSim exposes comparable resource descriptors and Benchmarks provides calibration data.

See the [QPlanner specification](https://github.com/quosep/docs/blob/main/specifications/qplanner.md) for the normative contract.

**Implementation status:** Initial Rust planner is implemented with QCI circuit profiling, explicit backend selection, deterministic built-in automatic selection, request-level preflight, and rejection explanations. The GitHub Actions workflow runs formatting, Clippy, and unit tests.


Circuit profiles include operations inside every QCI operation block and report `classical_if_count`. Backend selection checks the required `dynamic.classical_if` feature against backend capabilities; the QSim reference trajectory and stabilizer backends support it.
