macro_rules! refinement {
    (
        state: $state:ty,
        model: $model:ty,
        input: $input:ty,
        init: $init:path,
        agrees: $agrees:path,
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
            kani::cover!(true, "consistent pre-state");

            let actual = $apply(&mut state, &input);
            let expected = $predict(&mut model, &input);
            assert!(actual == expected, "transition outputs disagree");
            assert!($agrees(&state, &model), "post-states disagree");
        }
    };
}
