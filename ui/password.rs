use nsh_core::{
    element::{Input, ReturnKeyType, SubmitBehavior, input},
    prelude::*,
};

pub fn inputs(setup: bool, submit: impl Fn() + 'static) -> (Input, Option<Input>) {
    let done = input()
        .masked(true)
        .return_key_type(ReturnKeyType::Done)
        .submit_behavior(SubmitBehavior::Submit)
        .on_submit(move |_: &str| submit());
    if setup {
        let confirm = element_ref();
        let next = input()
            .masked(true)
            .return_key_type(ReturnKeyType::Next)
            .submit_behavior(SubmitBehavior::Submit)
            .on_submit(move |_: &str| confirm.focus());
        (next, Some(done.element_ref(&confirm)))
    } else {
        (done, None)
    }
}
