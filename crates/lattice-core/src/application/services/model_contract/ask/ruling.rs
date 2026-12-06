//! What rules on a statement before it settles: core's check of the text a
//! person reads, then the contract's own `accept`.

use super::super::shape::PerItem;
use super::super::shown::{Picked, Showing};
use super::{Answered, Refusal, Statement};

/// [`Answered::accept`] on `statement`, once the text it declares for a person
/// repeats no name `showing` showed.
pub(super) fn rule<C: Answered>(
    input: &C::Input,
    showing: &Showing<'_>,
    statement: &Statement<C>,
) -> Result<(), Refusal> {
    repeats_no_name::<C>(showing, statement)?;
    C::accept(input, statement)
}

/// [`Answered::accept_for`] on `statement` about `of`, once the text it
/// declares for a person repeats no name `showing` showed.
pub(super) fn rule_for<C>(
    input: &C::Input,
    showing: &Showing<'_>,
    of: &Picked<<C::Answer as PerItem>::Item>,
    statement: &Statement<C>,
) -> Result<(), Refusal>
where
    C: Answered,
    C::Answer: PerItem,
{
    repeats_no_name::<C>(showing, statement)?;
    C::accept_for(input, of, statement)
}

/// Refuses a statement whose text for a person writes a name `showing` showed.
fn repeats_no_name<C: Answered>(
    showing: &Showing<'_>,
    statement: &Statement<C>,
) -> Result<(), Refusal> {
    match C::prose(statement)
        .into_iter()
        .find_map(|text| showing.named_in(text))
    {
        Some(group) => Err(Refusal(format!(
            "Remove {group} from the text a person reads: it is a name from the request, \
             and a name belongs only in a field that points at what was shown."
        ))),
        None => Ok(()),
    }
}
