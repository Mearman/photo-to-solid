//! The closed sets of names that the architecture defines, each with its stable spelling.

use serde::{Deserialize, Serialize};

/// Declares a field-less enumeration whose stable spelling, serialised form, and full list come from one place.
macro_rules! names {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident = $text:literal,)+ }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        pub enum $name {
            $($(#[$vmeta])* #[serde(rename = $text)] $variant,)+
        }

        impl $name {
            /// Every value, in declaration order.
            pub const ALL: &'static [Self] = &[$(Self::$variant,)+];

            /// The stable spelling, which is also the serialised form.
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self { $(Self::$variant => $text,)+ }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.name())
            }
        }
    };
}

names! {
    /// What a user can do on every deployment target (`A-001`).
    Capability {
        /// Taking in photographs.
        ImageIngestion = "image-ingestion",
        /// Masking the object with foreground and background clicks.
        ClickGuidedMasking = "click-guided-masking",
        /// Setting the scale from an explicit signal.
        ScaleCalibration = "explicit-scale-calibration",
        /// Organic reconstruction.
        OrganicReconstruction = "organic-reconstruction",
        /// Parametric reconstruction.
        ParametricReconstruction = "parametric-reconstruction",
        /// Hybrid reconstruction.
        HybridReconstruction = "hybrid-reconstruction",
        /// Relief reconstruction.
        ReliefReconstruction = "relief-reconstruction",
        /// Choosing the route by hand.
        ManualRouteOverride = "manual-route-override",
        /// Repairing a solid that fails the topological gate.
        SolidifyingRepair = "solidifying-repair",
        /// Reporting printability.
        PrintabilityReporting = "printability-reporting",
        /// Exporting a printable solid.
        PrintableExport = "printable-solid-export",
        /// Exporting an exact boundary representation.
        ExactExport = "exact-boundary-representation-export",
    }
}

names! {
    /// The organic reconstruction routes (`A-008`, `A-084`).
    Route {
        /// Measurement-first reconstruction from many registered views.
        Measured = "measured",
        /// Generation conditioned on a few views.
        SparseView = "sparse-view",
        /// Generation from one image.
        SingleImage = "single-image",
        /// Relief from one viewpoint under several lights.
        Relief = "relief",
    }
}

names! {
    /// What a job makes of its photographs (`A-033`).
    JobMode {
        /// An organic solid.
        Organic = "organic",
        /// A parametric part.
        Parametric = "parametric",
        /// An organic solid with a parametric part in it.
        Hybrid = "hybrid",
    }
}

names! {
    /// What became of one accepted view (`A-094`).
    ViewStatus {
        /// The geometry of a part was built from it.
        Conditioned = "conditioned",
        /// It was only compared with the result.
        Checked = "checked",
        /// It was neither.
        Unused = "unused",
    }
}

names! {
    /// The explicit signals that may set millimetre scale (`A-011`).
    SignalType {
        /// A linear measurement that the user enters.
        UserMeasurement = "user-measurement",
        /// A detected printed target of declared size.
        PrintedTarget = "printed-scale-target",
        /// A depth prior from a qualified native sensor.
        NativeDepthPrior = "calibrated-native-depth-prior",
    }
}

names! {
    /// The states that a job can be in.
    JobState {
        /// A stage is running or about to run.
        Running = "running",
        /// Every requested stage has succeeded.
        Completed = "completed",
        /// A diagnosed failure ended the job.
        Failed = "failed",
        /// Memory ran out with no retry left (`A-108`).
        Halted = "halted",
        /// Only the user can supply the next decision or input.
        AwaitingChoice = "awaiting-choice",
        /// The user cancelled the job.
        Cancelled = "cancelled",
        /// A stage exceeded its time limit.
        TimedOut = "timed-out",
        /// Storage had no capacity for a write.
        StorageExhausted = "storage-exhausted",
        /// Storage failed for another reason than capacity.
        StorageError = "storage-error",
        /// A stored item that the job still needs is gone or unreadable.
        ArtefactEvicted = "artefact-evicted",
        /// No local route can serve the job until weights arrive.
        MissingWeights = "missing-weights",
    }
}

names! {
    /// The five pipeline stages, in the order in which they run (`A-005`).
    StageKind {
        /// Ingestion and masking.
        Ingestion = "ingestion-and-masking",
        /// Camera and scale calibration.
        Calibration = "camera-and-scale-calibration",
        /// Geometry reconstruction.
        Reconstruction = "geometry-reconstruction",
        /// Solidifying and printability verification.
        Solidification = "solidifying-and-printability",
        /// Export.
        Export = "export",
    }
}

impl StageKind {
    /// Whether the stage is heavy, which every stage but export is (`A-005`).
    #[must_use]
    pub const fn is_heavy(self) -> bool {
        !matches!(self, Self::Export)
    }
}

names! {
    /// The nine replaceable component contracts (`A-007`).
    ComponentKind {
        /// Separates the object from its background.
        Segmenter = "segmenter",
        /// Recovers scale and focal length.
        CalibrationSolver = "calibration-solver",
        /// Turns views into a shape.
        ReconstructionModel = "reconstruction-model",
        /// Executes neural graphs.
        InferenceRuntime = "inference-runtime",
        /// Compiles the parametric representation.
        ParametricCompiler = "parametric-compiler",
        /// Computes solid Booleans.
        SolidKernel = "solid-kernel",
        /// Measures printability.
        PrintabilityAnalyser = "printability-analyser",
        /// Writes export files.
        Exporter = "exporter",
        /// Dispatches compute kernels.
        ComputeBackend = "compute-backend",
    }
}

names! {
    /// Whether a surface region rests on measurement (`A-040`).
    ProvenanceTag {
        /// The region passed the support test.
        Measured = "measured",
        /// The region is not supported by measurement.
        Inferred = "inferred",
    }
}

impl Default for ProvenanceTag {
    /// A region is `inferred` until a support test says otherwise.
    fn default() -> Self {
        Self::Inferred
    }
}

names! {
    /// What an attempt is doing, which decides the outcome of a death in the middle of it (`A-109`).
    StepKind {
        /// The stage's own work.
        Stage = "stage",
        /// Decoding one image.
        ImageDecode = "image-decode",
        /// Compiling a parametric representation.
        ParametricCompile = "parametric-compile",
        /// Exporting an exact boundary representation.
        ExactExport = "exact-export",
    }
}

names! {
    /// The verdict of one check against a threshold.
    Verdict {
        /// The solid meets the threshold.
        Pass = "pass",
        /// The solid misses the threshold.
        Fail = "fail",
        /// The check needs a scale that the job lacks (`A-043`).
        BlockedUncalibrated = "blocked (uncalibrated)",
        /// The check could not finish (`A-138`).
        Incomplete = "incomplete",
    }
}

names! {
    /// The file formats of an export.
    ExportFormat {
        /// 3MF.
        ThreeMf = "3mf",
        /// Binary STL.
        Stl = "stl",
        /// STEP.
        Step = "step",
    }
}

names! {
    /// What the user is told about a solid beside its report.
    Notice {
        /// The solid is a relief (`A-183`).
        ReliefOnly = "this is a relief: undercuts, side walls, and the back were not recovered, and the photographs were read as if taken from far away",
        /// The solid was rebuilt as a thickened shell (`A-042`).
        ThickenedRebuild = "this was rebuilt as a thickened shell: openings, clearances, and small parts may have closed or vanished",
    }
}

names! {
    /// Whether a job has an accepted scale signal (`A-049`).
    CalibrationStatus {
        /// At least one scale signal is accepted.
        Calibrated = "calibrated",
        /// No scale signal is accepted.
        Uncalibrated = "uncalibrated",
    }
}

names! {
    /// The element type of a stored array.
    ElementType {
        /// 8-bit unsigned integer.
        U8 = "u8",
        /// 32-bit unsigned integer.
        U32 = "u32",
        /// 32-bit float.
        F32 = "f32",
        /// 64-bit float.
        F64 = "f64",
    }
}

impl ElementType {
    /// The size of one element in bytes.
    #[must_use]
    pub const fn size(self) -> u64 {
        match self {
            Self::U8 => 1,
            Self::U32 | Self::F32 => 4,
            Self::F64 => 8,
        }
    }
}

names! {
    /// The kinds of memory that a stage allocates, each released on its own when a boundary cannot be ended (`A-006`).
    MemoryKind {
        /// The process's own heap.
        Heap = "heap",
        /// Memory inside a native library.
        NativeLibrary = "native-library",
        /// Memory of a GPU or neural accelerator.
        Accelerator = "accelerator",
    }
}
