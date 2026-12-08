use quosep_qci::{Circuit, Gate, Operation, ValidationError};

/// QPlanner component SemVer.
pub const QPLANNER_VERSION: &str = env!("CARGO_PKG_VERSION");
use quosep_qsim::{
    BackendId, BackendKind, BackendRegistry, ExecutionMode, ExecutionRequest, SimulationError,
};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateCount {
    pub gate: Gate,
    pub count: usize,
}

/// Read-only structural summary of a validated QCI circuit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CircuitProfile {
    pub num_qubits: u32,
    pub num_clbits: u32,
    pub operation_count: usize,
    pub gate_count: usize,
    pub measurement_count: usize,
    pub reset_count: usize,
    pub barrier_count: usize,
    pub classical_if_count: usize,
    pub max_gate_arity: usize,
    pub max_control_count: usize,
    pub has_negative_controls: bool,
    pub is_clifford: bool,
    pub gate_counts: Vec<GateCount>,
    pub required_features: Vec<String>,
}

impl CircuitProfile {
    /// Validates and profiles a circuit without modifying it.
    pub fn analyze(circuit: &Circuit) -> Result<Self, PlanningError> {
        circuit.validate()?;

        let mut profile = Self {
            num_qubits: circuit.num_qubits,
            num_clbits: circuit.num_clbits,
            operation_count: circuit.operations.len()
                + circuit
                    .blocks
                    .iter()
                    .map(|block| block.operations.len())
                    .sum::<usize>(),
            gate_count: 0,
            measurement_count: 0,
            reset_count: 0,
            barrier_count: 0,
            classical_if_count: 0,
            max_gate_arity: 0,
            max_control_count: 0,
            has_negative_controls: false,
            is_clifford: true,
            gate_counts: Vec::new(),
            required_features: circuit.required_features.clone(),
        };

        for operation in circuit.operations.iter().chain(
            circuit
                .blocks
                .iter()
                .flat_map(|block| block.operations.iter()),
        ) {
            match operation {
                Operation::Gate(gate) => {
                    profile.gate_count += 1;
                    profile.max_gate_arity = profile.max_gate_arity.max(gate.gate.arity());
                    profile.max_control_count = profile.max_control_count.max(gate.controls.len());
                    profile.has_negative_controls |=
                        gate.controls.iter().any(|control| !control.value);
                    profile.is_clifford &= gate.is_clifford();

                    if let Some(entry) = profile
                        .gate_counts
                        .iter_mut()
                        .find(|entry| entry.gate == gate.gate)
                    {
                        entry.count += 1;
                    } else {
                        profile.gate_counts.push(GateCount {
                            gate: gate.gate,
                            count: 1,
                        });
                    }
                }
                Operation::Measure { .. } => profile.measurement_count += 1,
                Operation::Reset { .. } => profile.reset_count += 1,
                Operation::Barrier { .. } => profile.barrier_count += 1,
                Operation::IfElse { .. } => profile.classical_if_count += 1,
                Operation::IfElse { .. } => profile.classical_if_count += 1,
            }
        }

        Ok(profile)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendSelection {
    Auto,
    Explicit(BackendId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionKind {
    Automatic,
    Explicit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionReason {
    ExplicitBackend,
    StateVectorMode,
    StabilizerPreferredForTrajectory,
    StateVectorTrajectoryFallback,
    StabilizerShots,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectionCode {
    InvalidCircuit,
    UnsupportedRequiredFeature,
    UnsupportedGate,
    UnsupportedGateArity,
    UnsupportedControls,
    UnsupportedControlCount,
    UnsupportedControlledGate,
    UnsupportedNegativeControls,
    UnsupportedMeasurement,
    UnsupportedReset,
    UnsupportedExecutionMode,
    UnsupportedOperationForMode,
    UnknownBackend,
    BackendInternalError,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateRejection {
    pub backend: BackendId,
    pub code: RejectionCode,
    pub detail: String,
}

/// A plan preserves the caller's exact request. It does not execute it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionPlan {
    pub backend: BackendId,
    pub request: ExecutionRequest,
    pub profile: CircuitProfile,
    pub selection: SelectionKind,
    pub reason: SelectionReason,
    pub rejected_candidates: Vec<CandidateRejection>,
}

#[derive(Debug, Error)]
pub enum PlanningError {
    #[error("invalid QCI circuit: {0}")]
    InvalidCircuit(#[from] ValidationError),
    #[error("explicit backend {backend:?} is incompatible ({code:?}): {detail}")]
    ExplicitBackendIncompatible {
        backend: BackendId,
        code: RejectionCode,
        detail: String,
    },
    #[error("no backend can satisfy the requested execution semantics")]
    NoCompatibleBackend {
        rejected_candidates: Vec<CandidateRejection>,
    },
}

#[derive(Debug, Default)]
pub struct Planner;

impl Planner {
    pub const fn new() -> Self {
        Self
    }

    /// Plans against the built-in QSim backends.
    pub fn plan(
        &self,
        circuit: &Circuit,
        request: ExecutionRequest,
        selection: BackendSelection,
    ) -> Result<ExecutionPlan, PlanningError> {
        let registry = BackendRegistry::new();
        self.plan_with_registry(circuit, request, selection, &registry)
    }

    /// Plans against a caller-owned registry, which may include external
    /// backends. The caller retains ownership and performs execution.
    pub fn plan_with_registry(
        &self,
        circuit: &Circuit,
        request: ExecutionRequest,
        selection: BackendSelection,
        registry: &BackendRegistry,
    ) -> Result<ExecutionPlan, PlanningError> {
        let profile = CircuitProfile::analyze(circuit)?;

        match selection {
            BackendSelection::Explicit(backend) => {
                registry
                    .validate_request_by_id(&backend, circuit, request)
                    .map_err(|error| {
                        let rejection = rejection_for(backend.clone(), error);
                        PlanningError::ExplicitBackendIncompatible {
                            backend: backend.clone(),
                            code: rejection.code,
                            detail: rejection.detail,
                        }
                    })?;

                Ok(ExecutionPlan {
                    backend,
                    request,
                    profile,
                    selection: SelectionKind::Explicit,
                    reason: SelectionReason::ExplicitBackend,
                    rejected_candidates: Vec::new(),
                })
            }
            BackendSelection::Auto => self.plan_automatic(circuit, request, profile, registry),
        }
    }

    fn plan_automatic(
        &self,
        circuit: &Circuit,
        request: ExecutionRequest,
        profile: CircuitProfile,
        registry: &BackendRegistry,
    ) -> Result<ExecutionPlan, PlanningError> {
        let candidates: Vec<(BackendId, SelectionReason)> = match request.mode {
            ExecutionMode::StateVector => vec![(
                BackendId::from(BackendKind::StateVector),
                SelectionReason::StateVectorMode,
            )],
            ExecutionMode::Trajectory => vec![
                (
                    BackendId::from(BackendKind::Stabilizer),
                    SelectionReason::StabilizerPreferredForTrajectory,
                ),
                (
                    BackendId::from(BackendKind::StateVector),
                    SelectionReason::StateVectorTrajectoryFallback,
                ),
            ],
            ExecutionMode::Shots { .. } => vec![(
                BackendId::from(BackendKind::Stabilizer),
                SelectionReason::StabilizerShots,
            )],
        };

        let mut rejected_candidates = Vec::new();
        for (backend, reason) in candidates {
            match registry.validate_request_by_id(&backend, circuit, request) {
                Ok(()) => {
                    return Ok(ExecutionPlan {
                        backend,
                        request,
                        profile,
                        selection: SelectionKind::Automatic,
                        reason,
                        rejected_candidates,
                    });
                }
                Err(error) => rejected_candidates.push(rejection_for(backend, error)),
            }
        }

        Err(PlanningError::NoCompatibleBackend {
            rejected_candidates,
        })
    }
}

fn rejection_for(backend: BackendId, error: SimulationError) -> CandidateRejection {
    let code = match &error {
        SimulationError::InvalidCircuit(_) => RejectionCode::InvalidCircuit,
        SimulationError::UnknownBackend => RejectionCode::UnknownBackend,
        SimulationError::BackendExecutionFailed { .. } => RejectionCode::BackendInternalError,
        SimulationError::UnsupportedRequiredFeature(_) => RejectionCode::UnsupportedRequiredFeature,
        SimulationError::UnsupportedGate { .. }
        | SimulationError::BackendUnsupportedGate { .. } => RejectionCode::UnsupportedGate,
        SimulationError::BackendGateArityExceeded { .. } => RejectionCode::UnsupportedGateArity,
        SimulationError::BackendControlsUnsupported(_) => RejectionCode::UnsupportedControls,
        SimulationError::UnsupportedControlCount { .. }
        | SimulationError::BackendControlCountExceeded { .. } => {
            RejectionCode::UnsupportedControlCount
        }
        SimulationError::UnsupportedControlledGate { .. } => {
            RejectionCode::UnsupportedControlledGate
        }
        SimulationError::BackendNegativeControlsUnsupported(_) => {
            RejectionCode::UnsupportedNegativeControls
        }
        SimulationError::BackendMeasurementUnsupported(_) => RejectionCode::UnsupportedMeasurement,
        SimulationError::BackendResetUnsupported(_) => RejectionCode::UnsupportedReset,
        SimulationError::UnsupportedExecutionMode { .. } => RejectionCode::UnsupportedExecutionMode,
        SimulationError::UnsupportedOperationForMode { .. } => {
            RejectionCode::UnsupportedOperationForMode
        }
        SimulationError::AllocationFailed(_)
        | SimulationError::InvalidTableau
        | SimulationError::ReferenceExecution(_) => RejectionCode::BackendInternalError,
    };

    CandidateRejection {
        backend,
        code,
        detail: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quosep_qci::{GateOperation, Parameter};

    fn circuit(num_qubits: u32) -> Circuit {
        Circuit::new(num_qubits)
    }

    fn push_gate(circuit: &mut Circuit, gate: Gate, targets: Vec<u32>) {
        circuit
            .operations
            .push(Operation::Gate(GateOperation::new(gate, targets)));
    }

    #[test]
    fn profile_counts_operations_and_gate_families() {
        let mut input = circuit(2);
        input.num_clbits = 1;
        push_gate(&mut input, Gate::H, vec![0]);
        push_gate(&mut input, Gate::Cz, vec![0, 1]);
        input.operations.push(Operation::Measure {
            qubit: 0,
            target: 0,
            op_id: None,
        });
        input.operations.push(Operation::Reset {
            qubit: 1,
            op_id: None,
        });
        input.operations.push(Operation::Barrier {
            qubits: vec![0, 1],
            op_id: None,
        });

        let profile = CircuitProfile::analyze(&input).unwrap();
        assert_eq!(profile.num_qubits, 2);
        assert_eq!(profile.num_clbits, 1);
        assert_eq!(profile.operation_count, 5);
        assert_eq!(profile.gate_count, 2);
        assert_eq!(profile.measurement_count, 1);
        assert_eq!(profile.reset_count, 1);
        assert_eq!(profile.barrier_count, 1);
        assert_eq!(profile.max_gate_arity, 2);
        assert!(profile.is_clifford);
        assert_eq!(
            profile.gate_counts,
            vec![
                GateCount {
                    gate: Gate::H,
                    count: 1
                },
                GateCount {
                    gate: Gate::Cz,
                    count: 1
                }
            ]
        );
    }

    #[test]
    fn profile_uses_qci_clifford_classification_for_parameterized_rotations() {
        let mut clifford = circuit(1);
        clifford.operations.push(Operation::Gate(GateOperation {
            gate: Gate::Rz,
            targets: vec![0],
            params: vec![Parameter::angle_radians(std::f64::consts::FRAC_PI_2)],
            parameter_values: vec![],
            controls: vec![],
            op_id: None,
        }));
        assert!(CircuitProfile::analyze(&clifford).unwrap().is_clifford);

        let mut non_clifford = circuit(1);
        non_clifford.operations.push(Operation::Gate(GateOperation {
            gate: Gate::Rz,
            targets: vec![0],
            params: vec![Parameter::angle_radians(0.3)],
            parameter_values: vec![],
            controls: vec![],
            op_id: None,
        }));
        assert!(!CircuitProfile::analyze(&non_clifford).unwrap().is_clifford);
    }

    #[test]
    fn invalid_circuit_is_rejected_before_planning() {
        let mut invalid = circuit(1);
        push_gate(&mut invalid, Gate::X, vec![2]);
        assert!(matches!(
            Planner::new().plan(
                &invalid,
                ExecutionRequest::new(ExecutionMode::Trajectory, 1),
                BackendSelection::Auto
            ),
            Err(PlanningError::InvalidCircuit(_))
        ));
    }

    #[test]
    fn external_backend_can_be_registered_and_selected_explicitly() {
        let planner = Planner::new();
        let mut registry = BackendRegistry::new();
        let external_id = BackendId::new("vendor.reference").unwrap();
        registry
            .register(external_id.clone(), quosep_qsim::StateVectorBackend)
            .unwrap();

        assert!(registry.ids().contains(&external_id));
        let request = ExecutionRequest::new(ExecutionMode::Trajectory, 23);
        let plan = planner
            .plan_with_registry(
                &circuit(1),
                request,
                BackendSelection::Explicit(external_id.clone()),
                &registry,
            )
            .unwrap();

        assert_eq!(plan.backend, external_id);
        assert_eq!(plan.request, request);
        assert_eq!(plan.selection, SelectionKind::Explicit);
    }

    #[test]
    fn automatic_selection_does_not_use_external_registration_order() {
        let planner = Planner::new();
        let mut registry = BackendRegistry::new();
        registry
            .register(
                BackendId::new("vendor.reference").unwrap(),
                quosep_qsim::StateVectorBackend,
            )
            .unwrap();
        let plan = planner
            .plan_with_registry(
                &circuit(1),
                ExecutionRequest::new(ExecutionMode::Trajectory, 23),
                BackendSelection::Auto,
                &registry,
            )
            .unwrap();
        assert_eq!(plan.backend, BackendId::from(BackendKind::Stabilizer));
    }

    #[test]
    fn explicit_selection_never_falls_back() {
        let mut non_clifford = circuit(1);
        push_gate(&mut non_clifford, Gate::T, vec![0]);
        let error = Planner::new()
            .plan(
                &non_clifford,
                ExecutionRequest::new(ExecutionMode::Trajectory, 2),
                BackendSelection::Explicit(BackendId::from(BackendKind::Stabilizer)),
            )
            .unwrap_err();

        assert!(matches!(
            error,
            PlanningError::ExplicitBackendIncompatible {
                backend,
                code,
                ..
            } if backend == BackendId::from(BackendKind::Stabilizer)
                && code == RejectionCode::UnsupportedGate
        ));
    }

    #[test]
    fn automatic_trajectory_prefers_stabilizer_for_compatible_circuit() {
        let mut input = circuit(2);
        push_gate(&mut input, Gate::H, vec![0]);
        push_gate(&mut input, Gate::Cz, vec![0, 1]);
        let request = ExecutionRequest::new(ExecutionMode::Trajectory, 9);
        let plan = Planner::new()
            .plan(&input, request, BackendSelection::Auto)
            .unwrap();

        assert_eq!(plan.backend, BackendId::from(BackendKind::Stabilizer));
        assert_eq!(
            plan.reason,
            SelectionReason::StabilizerPreferredForTrajectory
        );
        assert_eq!(plan.request, request);
        assert!(plan.rejected_candidates.is_empty());
    }

    #[test]
    fn automatic_trajectory_falls_back_to_statevector_for_non_clifford_circuit() {
        let mut input = circuit(1);
        push_gate(&mut input, Gate::T, vec![0]);
        let plan = Planner::new()
            .plan(
                &input,
                ExecutionRequest::new(ExecutionMode::Trajectory, 9),
                BackendSelection::Auto,
            )
            .unwrap();

        assert_eq!(plan.backend, BackendId::from(BackendKind::StateVector));
        assert_eq!(plan.reason, SelectionReason::StateVectorTrajectoryFallback);
        assert_eq!(
            plan.rejected_candidates[0].backend,
            BackendId::from(BackendKind::Stabilizer)
        );
        assert_eq!(
            plan.rejected_candidates[0].code,
            RejectionCode::UnsupportedGate
        );
    }

    #[test]
    fn automatic_shots_select_stabilizer_and_preserve_output_shape() {
        let input = circuit(1);
        let request = ExecutionRequest::new(
            ExecutionMode::Shots {
                shots: 64,
                output: quosep_qsim::ShotOutput::AggregatedCounts,
            },
            42,
        );
        let plan = Planner::new()
            .plan(&input, request, BackendSelection::Auto)
            .unwrap();
        assert_eq!(plan.backend, BackendId::from(BackendKind::Stabilizer));
        assert_eq!(plan.request, request);
    }

    #[test]
    fn automatic_statevector_mode_selects_statevector_backend() {
        let input = circuit(1);
        let plan = Planner::new()
            .plan(
                &input,
                ExecutionRequest::new(ExecutionMode::StateVector, 0),
                BackendSelection::Auto,
            )
            .unwrap();
        assert_eq!(plan.backend, BackendId::from(BackendKind::StateVector));
        assert_eq!(plan.reason, SelectionReason::StateVectorMode);
    }

    #[test]
    fn no_compatible_backend_returns_rejection_reasons() {
        let mut input = circuit(1);
        input.required_features.push("future.dynamic".to_owned());
        let error = Planner::new()
            .plan(
                &input,
                ExecutionRequest::new(ExecutionMode::Trajectory, 0),
                BackendSelection::Auto,
            )
            .unwrap_err();
        assert!(matches!(
            error,
            PlanningError::NoCompatibleBackend {
                rejected_candidates
            } if rejected_candidates.len() == 2
        ));
    }

    #[test]
    fn planning_does_not_mutate_the_circuit() {
        let mut input = circuit(1);
        push_gate(&mut input, Gate::H, vec![0]);
        let before = input.clone();
        let _ = Planner::new().plan(
            &input,
            ExecutionRequest::new(ExecutionMode::Trajectory, 11),
            BackendSelection::Auto,
        );
        assert_eq!(input, before);
    }
}
