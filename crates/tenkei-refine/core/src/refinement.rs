/// Generate Kani harnesses named `initial_state` and `one_step` in the caller's module.
///
/// The caller provides an initial pair, an agreement predicate and two operations
/// that receive the same input. Kani generates the two states and input independently.
/// Optional `within` restricts the checked model/input pairs before either operation.
/// A successful proof says nothing about excluded pairs. Check the coverage goals too.
#[macro_export]
macro_rules! refinement {
    (
        state: $state:ty,
        model: $model:ty,
        input: $input:ty,
        init: $init:path,
        agrees: $agrees:path,
        $(within: $within:path,)?
        apply: $apply:path,
        predict: $predict:path,
        unwind: $unwind:literal $(,)?
    ) => {
        #[kani::proof]
        #[kani::unwind($unwind)]
        fn initial_state() {
            let (state, model): ($state, $model) = $init();
            assert!($agrees(&state, &model), "initial states disagree");
        }

        #[kani::proof]
        #[kani::unwind($unwind)]
        fn one_step() {
            let mut state: $state = kani::any();
            let mut model: $model = kani::any();
            let input: $input = kani::any();
            kani::assume($agrees(&state, &model));
            $(kani::assume($within(&model, &input));)?
            kani::cover!(true, "consistent pre-state");

            let actual = $apply(&mut state, &input);
            let expected = $predict(&mut model, &input);
            assert!(actual == expected, "transition outputs disagree");
            assert!($agrees(&state, &model), "post-states disagree");
        }
    };
}
