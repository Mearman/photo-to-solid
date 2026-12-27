//! Converted weights as the inference runtime of the orchestrator reads them.

use std::ops::Range;
use std::rc::Rc;

use core_contracts::LocalFuture;
use core_contracts::stage::{StageContext, StageError};
use orchestrator::inference::{OpenWeight, StoredTensor, WeightFormat};

use crate::kernel::WeightPrecision;
use crate::weights::{Header, StoredWeight, Tensor, WeightError, WeightFile, unpack_row};

/// The bytes that hold the magic number, the version, and the length of the table.
const HEAD: usize = 12;

/// The project's weight format, read from the artefact store chunk by chunk.
#[derive(Clone, Copy, Debug, Default)]
pub struct StoredModels;

struct Model {
    header: Header,
    file: StoredWeight,
}

fn refused(weight: &str, error: &WeightError) -> StageError {
    StageError::Artefact(format!("{weight}: {error}"))
}

/// The size of a cached weight in bytes.
async fn size(context: &dyn StageContext, weight: &str, chunk: u64) -> Result<u64, StageError> {
    let mut size = 0;
    for index in 0.. {
        match context.read_weight(weight, index).await? {
            Some(bytes) if bytes.len() as u64 == chunk => size += chunk,
            Some(bytes) => return Ok(size + bytes.len() as u64),
            None => break,
        }
    }
    Ok(size)
}

impl WeightFormat for StoredModels {
    fn open<'a>(
        &'a self,
        context: &'a dyn StageContext,
        weight: &'a str,
    ) -> LocalFuture<'a, Result<Rc<dyn OpenWeight>, StageError>> {
        Box::pin(async move {
            let file = StoredWeight {
                identifier: weight.to_owned(),
                chunk: context.chunk_size(),
            };
            let mut head = vec![0; HEAD];
            file.read(context, 0, &mut head).await?;
            let length = Header::length(&head).map_err(|error| refused(weight, &error))?;
            let size = size(context, weight, file.chunk).await?;
            if length > size {
                let error = WeightError::Malformed("its table is cut short".to_owned());
                return Err(refused(weight, &error));
            }
            head.resize(length as usize, 0);
            file.read(context, 0, &mut head).await?;
            let header = Header::read(&head, size).map_err(|error| refused(weight, &error))?;
            let model: Rc<dyn OpenWeight> = Rc::new(Model { header, file });
            Ok(model)
        })
    }
}

impl Model {
    fn find(&self, name: &str) -> Option<&Tensor> {
        self.header.tensor(name).ok()
    }
}

impl OpenWeight for Model {
    fn tensor(&self, name: &str) -> Option<StoredTensor> {
        let tensor = self.find(name)?;
        Some(StoredTensor {
            precision: tensor.precision.name().to_owned(),
            rows: tensor.rows,
            columns: tensor.columns,
            row_bytes: tensor.precision.row_bytes(tensor.columns),
        })
    }

    fn read<'a>(
        &'a self,
        context: &'a dyn StageContext,
        name: &'a str,
        rows: Range<u32>,
        target: &'a mut [u8],
    ) -> LocalFuture<'a, Result<(), StageError>> {
        let missing = || StageError::Artefact(format!("the weight has no tensor {name}"));
        match self.find(name).filter(|tensor| rows.end <= tensor.rows) {
            Some(tensor) => self.file.read(context, tensor.range(&rows).start, target),
            None => Box::pin(std::future::ready(Err(missing()))),
        }
    }

    fn unpack(&self, tensor: &StoredTensor, row: &[u8], target: &mut [f32]) {
        let mut precisions = WeightPrecision::ALL.iter();
        if let Some(own) = precisions.find(|own| own.name() == tensor.precision) {
            unpack_row(*own, row, target);
        }
    }
}
