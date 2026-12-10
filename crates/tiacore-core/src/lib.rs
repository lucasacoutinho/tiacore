use vstd::prelude::*;

verus! {

pub fn placeholder_verified() -> (out: bool)
    ensures out == true
{
    true
}

} // verus!
