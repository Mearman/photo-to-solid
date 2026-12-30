//! The third stage: sends the accepted photographs to the route that the job calls for, and reports what became of each (`A-008`, `A-033`, `A-051`, `A-066`, `A-094`).

use std::rc::Rc;

use core_contracts::LocalFuture;
use core_contracts::artefact::{ArtefactRef, ContentAddress};
use core_contracts::choices::{
    MarkedRegion, Placement, Question, RouteReport, UserChoices, ViewUse, made,
};
use core_contracts::component::{ComponentFuture, ReconstructionModel, ReconstructionViews};
use core_contracts::ladder::{Configuration, MemoryTier};
use core_contracts::names::{JobMode, Route, StageKind, StepKind, ViewStatus};
use core_contracts::schema::{CameraPoses, Diagnostic, Mask, RawInput};
use core_contracts::stage::{
    PeakEstimate, Progress, ReconstructionInput, ReconstructionOutput, ReconstructionStage,
    STAGE_CONTRACT, StageContext, StageDeclaration, StageError, read_artefact, write_artefact,
};
use core_contracts::version::ContractVersion;

use crate::routing::{Coverage, Decision, RouteLimits, Shipped};

/// The seed of every model that draws random numbers, so that a job repeats.
pub const SEED: u64 = 0x5032_5301;

/// Where the cameras of a set may come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PosedBy {
    /// A prior alone, in a build without registration (`A-150`).
    Prior,
    /// A prior that the photographs agree with, or else registration (`A-038`).
    PriorOrRegistration,
    /// Registration, whatever a prior says, as the measured route needs it.
    Registration,
}

/// A set of photographs whose cameras are known.
#[derive(Clone, Debug, PartialEq)]
pub struct Registered {
    /// The poses, in pixels of the photographs as submitted.
    pub poses: ArtefactRef<CameraPoses>,
    /// What decides about the measured route.
    pub coverage: Coverage,
    /// What the user is told about where the poses came from.
    pub notices: Vec<String>,
}

/// How a posed view agrees with a shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Agreement {
    /// The factor that fits the shape's projected outline to the view's.
    pub scale: f64,
    /// The intersection of both outlines divided by their union.
    pub overlap: f64,
}

impl Agreement {
    /// How the view disagrees with the shape, in words for the user, or `None` if it agrees.
    #[must_use]
    pub fn mismatch(&self, limits: &RouteLimits) -> Option<String> {
        let mut wrong = Vec::new();
        if (self.scale - 1.0).abs() > limits.scale_conflict {
            wrong.push(format!(
                "the object appears {:.1}% {} there than the solid would",
                (self.scale - 1.0).abs() * 100.0,
                if self.scale > 1.0 {
                    "larger"
                } else {
                    "smaller"
                }
            ));
        }
        if self.overlap < limits.secondary_overlap {
            wrong.push(format!(
                "its outline and the solid's overlap by only {:.0}%",
                self.overlap * 100.0
            ));
        }
        (!wrong.is_empty()).then(|| {
            format!(
                "This photo contradicts the solid: {}.",
                wrong.join(", and ")
            )
        })
    }
}

/// Where a generated shape stands, and how well it fits there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    /// The placement in the frame of the poses.
    pub placement: Placement,
    /// The intersection of the shape's outline and the primary view's divided by their union.
    pub overlap: f64,
}

/// The camera geometry that the dispatcher needs. `crates/measured-recon` implements it, and views are numbered as in the [`ReconstructionViews`] given.
pub trait ViewGeometry {
    /// Finds the cameras of the views from an accepted prior or by registration, or gives `None` where the photographs do not allow it.
    fn register<'a>(
        &'a self,
        context: &'a dyn StageContext,
        views: &'a ReconstructionViews,
        by: PosedBy,
    ) -> ComponentFuture<'a, Option<Registered>>;

    /// The primary view as `A-066` defines it, given the poses in `views` and the images that have an assigned axis.
    fn primary<'a>(
        &'a self,
        context: &'a dyn StageContext,
        views: &'a ReconstructionViews,
        axes: &'a [ContentAddress],
    ) -> ComponentFuture<'a, usize>;

    /// The views that silhouette carving would use with the poses in `views`, or why the set is not eligible.
    fn eligible<'a>(
        &'a self,
        context: &'a dyn StageContext,
        views: &'a ReconstructionViews,
    ) -> ComponentFuture<'a, Result<Vec<usize>, String>>;

    /// Places a generated shape in the camera of the primary view (`A-008`), or says why it cannot. `beside` is a part in the same frame, at whose depth the shape is placed where no registered point fixes one (`A-093`).
    fn place<'a>(
        &'a self,
        context: &'a dyn StageContext,
        views: &'a ReconstructionViews,
        primary: usize,
        shape: &'a ReconstructionOutput,
        beside: Option<&'a ReconstructionOutput>,
    ) -> ComponentFuture<'a, Result<Placed, String>>;

    /// The outline of a parametric part in one photograph: the region that the user marked, and what the organic part hides of it. Pixels of the object that the region encloses belong to it, and enclosed pixels of the background are a hole in the part.
    fn region<'a>(
        &'a self,
        context: &'a dyn StageContext,
        object: ArtefactRef<Mask>,
        region: &'a MarkedRegion,
    ) -> ComponentFuture<'a, ArtefactRef<Mask>>;

    /// The outline of the organic part in one photograph: what of the object the user has not marked, with a seam into the marked region along which both parts are joined.
    fn rest<'a>(
        &'a self,
        context: &'a dyn StageContext,
        object: ArtefactRef<Mask>,
        region: &'a MarkedRegion,
    ) -> ComponentFuture<'a, ArtefactRef<Mask>>;

    /// Compares a placed shape with one posed view, or gives `None` for a view without a pose.
    fn compare<'a>(
        &'a self,
        context: &'a dyn StageContext,
        views: &'a ReconstructionViews,
        view: usize,
        shape: &'a ReconstructionOutput,
        placement: &'a Placement,
    ) -> ComponentFuture<'a, Option<Agreement>>;
}

/// The models of a build, by the slot that they fill.
#[derive(Clone)]
pub struct Routes {
    /// The measured route, or `None` in a build that withholds it (`A-150`).
    pub measured: Option<Rc<dyn ReconstructionModel>>,
    /// Whether the build has registration.
    pub registration: bool,
    /// A model that is conditioned on several views, where the build has one (`A-031`).
    pub sparse: Option<Rc<dyn ReconstructionModel>>,
    /// Silhouette carving.
    pub carving: Rc<dyn ReconstructionModel>,
    /// The models for one image. The first is the one of a job that names none.
    pub single: Vec<Rc<dyn ReconstructionModel>>,
    /// The models for a relief, likewise.
    pub relief: Vec<Rc<dyn ReconstructionModel>>,
    /// The models that emit the parametric representation, likewise.
    pub parametric: Vec<Rc<dyn ReconstructionModel>>,
}

/// The default third stage.
#[derive(Clone)]
pub struct Reconstruction {
    /// The thresholds of the dispatcher.
    pub limits: RouteLimits,
    /// The models.
    pub routes: Routes,
    /// The camera geometry.
    pub geometry: Rc<dyn ViewGeometry>,
    /// The memory in bytes that the stage holds at most at a tier, with a number of photos of at most so many pixels each.
    pub peak: fn(MemoryTier, usize, u64) -> u64,
}

/// An organic shape with all that its job is told about it.
struct Shaped {
    output: ReconstructionOutput,
    report: RouteReport,
    /// The generated shape's primary view, if it was not placed yet.
    unplaced: Option<usize>,
}

fn diagnosed(reason: impl Into<String>) -> StageError {
    StageError::Diagnosed(diagnostic(reason))
}

fn diagnostic(reason: impl Into<String>) -> Diagnostic {
    Diagnostic {
        stage: StageKind::Reconstruction,
        reason: reason.into(),
        subject: None,
    }
}

/// The model that this attempt runs in a slot: the one that the job names, or else the first.
fn chosen<'a>(
    slot: &'a [Rc<dyn ReconstructionModel>],
    context: &dyn StageContext,
    what: &str,
) -> Result<&'a Rc<dyn ReconstructionModel>, StageError> {
    let named = context.component();
    let named = named.and_then(|id| slot.iter().find(|model| model.info().id == id));
    named
        .or_else(|| slot.first())
        .ok_or_else(|| diagnosed(format!("This build has no component for {what}.")))
}

impl Reconstruction {
    /// What `ids` says of each view.
    async fn images(
        context: &dyn StageContext,
        views: &[ArtefactRef<RawInput>],
    ) -> Result<Vec<ContentAddress>, StageError> {
        let mut images = Vec::with_capacity(views.len());
        for view in views {
            images.push(read_artefact(context, *view).await?.image);
        }
        Ok(images)
    }

    /// Runs a model and states what it did with every view: what the model reports itself, or that it conditioned on all.
    async fn run_model(
        &self,
        context: &dyn StageContext,
        model: &Rc<dyn ReconstructionModel>,
        views: &ReconstructionViews,
        route: Option<Route>,
        manual: bool,
    ) -> Result<Shaped, StageError> {
        let id = model.info().id;
        context.step(StepKind::Stage, Some(&id)).await?;
        let output = model.reconstruct(context, views, SEED).await?;
        let own = match output.report {
            Some(report) => read_artefact(context, report).await?,
            None => RouteReport {
                route,
                manual,
                components: Vec::new(),
                views: Vec::new(),
                notices: Vec::new(),
            },
        };
        let mut uses = own.views;
        for image in Self::images(context, &views.images).await? {
            if !uses.iter().any(|used| used.image == image) {
                uses.push(ViewUse {
                    image,
                    status: ViewStatus::Conditioned,
                    diagnostic: None,
                });
            }
        }
        Ok(Shaped {
            report: RouteReport {
                route,
                manual,
                components: vec![id],
                views: uses,
                notices: own.notices,
            },
            output: ReconstructionOutput {
                poses: output.poses.or(views.poses),
                ..output
            },
            unplaced: None,
        })
    }

    /// Generates from the primary view (`A-066`). Its placement and the check of the other views follow in [`Self::settle`].
    #[expect(clippy::too_many_arguments)]
    async fn generate(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
        rest: Option<&ReconstructionViews>,
        axes: &[ContentAddress],
        route: Route,
        manual: bool,
        why: Option<String>,
    ) -> Result<Shaped, StageError> {
        let views = &ReconstructionViews {
            poses: views.poses,
            ..rest.unwrap_or(views).clone()
        };
        let primary = match views.images.len() {
            1 => 0,
            _ => self.geometry.primary(context, views, axes).await?,
        };
        let (Some(image), Some(mask)) = (views.images.get(primary), views.masks.get(primary))
        else {
            return Err(StageError::Artefact("there is no primary view".to_owned()));
        };
        let alone = ReconstructionViews {
            images: vec![*image],
            masks: vec![*mask],
            ..views.clone()
        };
        let model = chosen(&self.routes.single, context, "one photo")?;
        let mut shaped = self
            .run_model(context, model, &alone, Some(route), manual)
            .await?;
        shaped.report.notices.extend(why);
        shaped.unplaced = Some(primary);
        Ok(shaped)
    }

    /// Places a generated shape in the camera of its primary view, and compares it with the other views (`A-008`).
    async fn settle(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
        shaped: &mut Shaped,
        beside: Option<&ReconstructionOutput>,
    ) -> Result<(), StageError> {
        let Some(primary) = shaped.unplaced.take() else {
            return Ok(());
        };
        let images = Self::images(context, &views.images).await?;
        let placed = match views.poses {
            None => Err("Its camera is not known, so nothing can be compared with it.".to_owned()),
            Some(_) => {
                self.geometry
                    .place(context, views, primary, &shaped.output, beside)
                    .await?
            }
        };
        // A shape whose outline does not fit is kept as it was generated, and no other view can speak for or against it.
        let placed = placed.and_then(|placed| {
            if placed.overlap < self.limits.secondary_overlap {
                Err(format!(
                    "The solid's outline fits the photo that it was made from by only {:.0}%, so it cannot be compared with this one.",
                    placed.overlap * 100.0
                ))
            } else {
                Ok(placed)
            }
        });
        if let Ok(placed) = &placed {
            shaped.output.placement = Some(write_artefact(context, &placed.placement).await?);
            shaped.output.poses = views.poses;
        } else {
            // Poses in another frame than the shape's say nothing about it.
            shaped.output.poses = None;
        }
        for (view, image) in images.into_iter().enumerate() {
            if view == primary {
                continue;
            }
            let (status, diagnostic) = match &placed {
                Err(reason) => (ViewStatus::Unused, Some(reason.clone())),
                Ok(placed) => {
                    let compared = self.geometry.compare(
                        context,
                        views,
                        view,
                        &shaped.output,
                        &placed.placement,
                    );
                    match compared.await? {
                        Some(agreement) => (ViewStatus::Checked, agreement.mismatch(&self.limits)),
                        None => (
                            ViewStatus::Unused,
                            Some("Where this photo was taken from could not be found.".to_owned()),
                        ),
                    }
                }
            };
            // A view that the model was conditioned on stays so, and is told how it disagrees.
            let known = shaped.report.views.iter_mut();
            match known.into_iter().find(|used| used.image == image) {
                Some(own) => own.diagnostic = diagnostic,
                None => shaped.report.views.push(ViewUse {
                    image,
                    status,
                    diagnostic,
                }),
            }
        }
        Ok(())
    }

    /// The rules for small sets (`A-066`).
    async fn small_set(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
        rest: Option<&ReconstructionViews>,
        axes: &[ContentAddress],
        manual: bool,
    ) -> Result<Shaped, StageError> {
        let route = Route::SparseView;
        if let Some(model) = &self.routes.sparse {
            let mut views = views.clone();
            if let Some(found) = self.register(context, &views, false).await? {
                views.poses = Some(found.poses);
            }
            // The model works in the frame of its first view, so that one is the primary.
            let primary = self.geometry.primary(context, &views, axes).await?;
            let mut first = views.clone();
            first.images[..=primary].rotate_right(1);
            first.masks[..=primary].rotate_right(1);
            let mut shaped = self
                .run_model(context, model, &first, Some(route), manual)
                .await?;
            shaped.output.poses = views.poses;
            shaped.unplaced = Some(primary);
            return Ok(shaped);
        }
        let mut views = views.clone();
        let mut notices = Vec::new();
        if let Some(found) = self.register(context, &views, false).await? {
            views.poses = Some(found.poses);
            notices = found.notices;
        }
        let eligible = match views.poses {
            Some(_) => self.geometry.eligible(context, &views).await?,
            None => Err(
                "The photos show too little of the same places to find where they were taken from."
                    .to_owned(),
            ),
        };
        let mut shaped = match eligible {
            Ok(used) => {
                let mut shaped = self
                    .run_model(context, &self.routes.carving, &views, Some(route), manual)
                    .await?;
                let images = Self::images(context, &views.images).await?;
                for view in &mut shaped.report.views {
                    let at = images.iter().position(|image| *image == view.image);
                    if !at.is_some_and(|at| used.contains(&at)) {
                        view.status = ViewStatus::Unused;
                        view.diagnostic = Some(
                            "Where this photo was taken from is not known closely enough."
                                .to_owned(),
                        );
                    }
                }
                shaped
            }
            Err(reason) => {
                self.generate(context, &views, rest, axes, route, manual, Some(reason))
                    .await?
            }
        };
        shaped.output.poses = views.poses;
        shaped.report.notices.extend(notices);
        Ok(shaped)
    }

    /// Finds the cameras, by registration where the build has it and otherwise from a prior alone (`A-150`).
    async fn register(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
        dense: bool,
    ) -> Result<Option<Registered>, StageError> {
        if !self.routes.registration && views.priors.is_empty() {
            return Ok(None);
        }
        context.step(StepKind::Stage, Some("registration")).await?;
        let by = match (self.routes.registration, dense) {
            (false, _) => PosedBy::Prior,
            (true, false) => PosedBy::PriorOrRegistration,
            (true, true) => PosedBy::Registration,
        };
        self.geometry.register(context, views, by).await
    }

    /// Runs the organic route. A shape that is generated is made from `rest` where a hybrid gives one, since what a model invents behind the outline of the whole object would grow out round the part.
    async fn organic(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
        rest: Option<&ReconstructionViews>,
        route: Option<Route>,
        choices: &UserChoices,
    ) -> Result<Shaped, StageError> {
        let axes: Vec<_> = choices.axes.iter().map(|axis| axis.image).collect();
        let manual = route.is_some();
        let shipped = Shipped {
            dense: self.routes.measured.is_some(),
            registration: self.routes.registration,
        };
        match self.limits.first(views.images.len(), route, shipped) {
            Decision::Refuse(reason) => Err(diagnosed(reason)),
            Decision::Run(Route::Relief) => {
                let model = chosen(&self.routes.relief, context, "a relief")?;
                self.run_model(context, model, views, Some(Route::Relief), manual)
                    .await
            }
            Decision::Run(Route::SingleImage) => {
                let mut views = views.clone();
                if views.images.len() > 1
                    && let Some(found) = self.register(context, &views, false).await?
                {
                    views.poses = Some(found.poses);
                }
                let route = Route::SingleImage;
                let mut shaped = self
                    .generate(context, &views, rest, &axes, route, manual, None)
                    .await?;
                shaped.output.poses = views.poses;
                Ok(shaped)
            }
            Decision::Run(_) => self.small_set(context, views, rest, &axes, manual).await,
            Decision::Register => {
                let found = self.register(context, views, true).await?;
                let coverage = found.as_ref().map(|found| &found.coverage);
                match (self.limits.after_registration(coverage, manual), found) {
                    (Ok(()), Some(found)) => {
                        let model = self.routes.measured.as_ref().ok_or_else(|| {
                            diagnosed("This build does not contain the measured route.")
                        })?;
                        let views = ReconstructionViews {
                            poses: Some(found.poses),
                            ..views.clone()
                        };
                        self.measured(context, model, &views, manual).await
                    }
                    (Ok(()), None) => Err(diagnosed("registration found nothing")),
                    (Err(reason), _) if manual => Err(diagnosed(reason)),
                    (Err(_), _) if choices.sparse_view_accepted => {
                        self.small_set(context, views, rest, &axes, false).await
                    }
                    (Err(reason), _) => {
                        let offer = format!(
                            "{reason} The sparse-view route can still make a solid from these photos, and invents what they do not show."
                        );
                        Err(StageError::Question(
                            Question::SparseViewRoute,
                            diagnostic(offer),
                        ))
                    }
                }
            }
        }
    }

    async fn measured(
        &self,
        context: &dyn StageContext,
        model: &Rc<dyn ReconstructionModel>,
        views: &ReconstructionViews,
        manual: bool,
    ) -> Result<Shaped, StageError> {
        let mut shaped = self
            .run_model(context, model, views, Some(Route::Measured), manual)
            .await?;
        if let Some(poses) = views.poses {
            let posed = read_artefact(context, poses).await?;
            for view in &mut shaped.report.views {
                if posed.unregistered.contains(&view.image) {
                    view.status = ViewStatus::Unused;
                    view.diagnostic =
                        Some("Where this photo was taken from could not be found.".to_owned());
                }
            }
        }
        Ok(shaped)
    }

    /// The masks of the parametric part: each view's marked region where it has one. A view without a marking says nothing about the part.
    async fn marked(
        &self,
        context: &dyn StageContext,
        images: &[ContentAddress],
        objects: &[ArtefactRef<Mask>],
        choices: &UserChoices,
    ) -> Result<Vec<Option<ArtefactRef<Mask>>>, StageError> {
        let mut masks = Vec::with_capacity(images.len());
        for (image, object) in images.iter().zip(objects) {
            let region = choices.regions.iter().find(|region| region.image == *image);
            masks.push(match region {
                Some(region) => Some(self.geometry.region(context, *object, region).await?),
                None => None,
            });
        }
        Ok(masks)
    }

    /// Makes a parametric part of the views (`A-065`, `A-151`).
    async fn part(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
    ) -> Result<Shaped, StageError> {
        let model = chosen(&self.routes.parametric, context, "parametric parts")?;
        self.run_model(context, model, views, None, false).await
    }

    async fn hybrid(
        &self,
        context: &dyn StageContext,
        views: &ReconstructionViews,
        route: Option<Route>,
        choices: &UserChoices,
    ) -> Result<Shaped, StageError> {
        if choices.regions.is_empty() {
            return Err(diagnosed(crate::supervisor::NO_REGION));
        }
        let images = Self::images(context, &views.images).await?;
        let mut rest = ReconstructionViews {
            images: Vec::new(),
            masks: Vec::new(),
            ..views.clone()
        };
        for ((view, object), image) in views.images.iter().zip(&views.masks).zip(&images) {
            if let Some(region) = choices.regions.iter().find(|region| region.image == *image) {
                rest.images.push(*view);
                rest.masks
                    .push(self.geometry.rest(context, *object, region).await?);
            }
        }
        if rest.images.is_empty() {
            return Err(diagnosed("No marked region belongs to an accepted photo."));
        }
        let mut organic = self
            .organic(context, views, Some(&rest), route, choices)
            .await?;
        let generated = organic.unplaced.is_some();
        // The part takes the poses of whatever route the organic shape took, so that both stand in one frame.
        let mut own = ReconstructionViews {
            images: Vec::new(),
            masks: Vec::new(),
            poses: organic.output.poses,
            ..views.clone()
        };
        let marked = self.marked(context, &images, &views.masks, choices).await?;
        for (image, mask) in views.images.iter().zip(marked) {
            if let Some(mask) = mask {
                own.images.push(*image);
                own.masks.push(mask);
            }
        }
        let part = self.part(context, &own).await?;
        // A part from assigned axes or from one photo gives the cameras of its views itself.
        let posed = ReconstructionViews {
            poses: part.output.poses,
            ..rest
        };
        self.settle(context, &posed, &mut organic, Some(&part.output))
            .await?;
        let Shaped {
            mut output,
            mut report,
            ..
        } = organic;
        if generated && output.placement.is_none() {
            return Err(diagnosed(
                "The organic solid and the parametric part could not be brought into one frame. Assign an axis to the photo that shows both best, or take more photos.",
            ));
        }
        let core_contracts::stage::ReconstructedShape::Parametric(shape) = part.output.shape else {
            return Err(StageError::Artefact(
                "the part is not parametric".to_owned(),
            ));
        };
        output.part = Some(shape);
        output.part_provenance = Some(part.output.provenance);
        for used in part.report.views {
            // A view from which either part was built counts as conditioned.
            match report.views.iter_mut().find(|own| own.image == used.image) {
                Some(own) if used.status == ViewStatus::Conditioned => *own = used,
                Some(_) => {}
                None => report.views.push(used),
            }
        }
        for image in images {
            if !report.views.iter().any(|used| used.image == image) {
                report.views.push(ViewUse {
                    image,
                    status: ViewStatus::Unused,
                    diagnostic: Some(
                        "This photo carries no marking, so it cannot be compared with either part."
                            .to_owned(),
                    ),
                });
            }
        }
        report.components.extend(part.report.components);
        report.notices.extend(part.report.notices);
        if choices.regions.len() == 1 {
            report.notices.push("Only one photo carries a marking, so an offset of the part along its line of sight cannot be checked.".to_owned());
        }
        Ok(Shaped {
            output,
            report,
            unplaced: None,
        })
    }

    async fn solve(
        &self,
        context: &dyn StageContext,
        input: &ReconstructionInput,
    ) -> Result<ReconstructionOutput, StageError> {
        let mut largest = 0;
        for image in &input.images {
            let raw = read_artefact(context, *image).await?;
            largest = largest.max(u64::from(raw.width) * u64::from(raw.height));
        }
        let tier = context.configuration().memory_tier;
        context.admit((self.peak)(tier, input.images.len(), largest))?;
        let choices = match input.choices {
            Some(choices) => read_artefact(context, choices).await?,
            None => UserChoices::default(),
        };
        let mut views = ReconstructionViews {
            images: input.images.clone(),
            masks: input.masks.clone(),
            poses: input.poses,
            priors: input.priors.clone(),
            choices: input.choices,
            calibration: Some(input.calibration),
        };
        let mut shaped = match made(input.mode, input.route) {
            JobMode::Organic => {
                let mut shaped = self
                    .organic(context, &views, None, input.route, &choices)
                    .await?;
                views.poses = shaped.output.poses.or(input.poses);
                self.settle(context, &views, &mut shaped, None).await?;
                shaped
            }
            JobMode::Parametric => {
                if views.images.len() > 1
                    && let Some(found) = self.register(context, &views, false).await?
                {
                    views.poses = Some(found.poses);
                }
                self.part(context, &views).await?
            }
            JobMode::Hybrid => self.hybrid(context, &views, input.route, &choices).await?,
        };
        let order = Self::images(context, &input.images).await?;
        let place = |used: &ViewUse| order.iter().position(|image| *image == used.image);
        shaped.report.views.sort_by_key(place);
        let mut told = Vec::new();
        for notice in std::mem::take(&mut shaped.report.notices) {
            if !told.contains(&notice) {
                told.push(notice);
            }
        }
        shaped.report.notices = told;
        shaped.output.report = Some(write_artefact(context, &shaped.report).await?);
        Ok(shaped.output)
    }
}

impl ReconstructionStage for Reconstruction {
    fn contract(&self) -> ContractVersion {
        STAGE_CONTRACT
    }

    fn declare(&self, input: &ReconstructionInput, own: &Configuration) -> StageDeclaration {
        let views = input.images.len().max(1);
        // The input names its photos by address, so their sizes are known only once the stage reads them.
        let bytes = (self.peak)(own.memory_tier, views, u64::MAX);
        StageDeclaration {
            peak: PeakEstimate {
                bytes,
                derivation: format!(
                    "the fields of a solid and the working pixels of {views} photos at the memory tier {}",
                    own.memory_tier.name()
                ),
            },
            work: 1_000_000_000 * views as u64,
            progress: Progress::WorkUnits {
                expected: views as u64,
            },
        }
    }

    fn run<'a>(
        &'a self,
        context: &'a dyn StageContext,
        input: &'a ReconstructionInput,
    ) -> LocalFuture<'a, Result<ReconstructionOutput, StageError>> {
        Box::pin(self.solve(context, input))
    }
}
