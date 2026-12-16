use fes2_model::{ErrorCode, FesError, MigrateOutcome, MigrateRequest};

pub fn exec_migrate(req: &MigrateRequest) -> Result<MigrateOutcome, FesError> {
    Err(FesError::new(
        ErrorCode::InvalidArgument,
        format!(
            "'fes migrate' for '{}' will be implemented in Wave 2",
            req.source.display()
        ),
    ))
}
