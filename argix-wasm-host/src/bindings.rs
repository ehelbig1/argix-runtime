use wasmtime::component::*;

bindgen!({
    world: "automation-node",
    path: "../wit/argix.wit",
    imports: {
        default: async,
    },
    exports: {
        default: async,
    }
});
