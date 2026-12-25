//! A Blend operation can have `turned` (its passes run between the other two edges of the picked
//! faces instead of the two Blend finds; without picked curves only). Missing means false. The last
//! release does not know the field: it warns about the newer format, opens the design, and keeps
//! `manufacture` as it was read when it saves.
