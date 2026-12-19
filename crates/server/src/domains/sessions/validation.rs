use crate::domains::common::CommandError;

pub(super) fn limit_validation_error(
    _: crate::domains::validation::ValidationError,
) -> CommandError {
    CommandError::bad_request(crate::domains::validation::VALIDATION_ERROR_MESSAGE)
}
