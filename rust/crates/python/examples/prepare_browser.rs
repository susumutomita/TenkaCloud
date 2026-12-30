//! Give the browser's WebAssembly engine the same memory and execution limits as wasmi.
//! Run once when building a page, never on the visitor's device.

use std::io::{Read, Write};
use std::path::PathBuf;

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use tenkacloud_python::{INTERPRETER, LIBRARY, MEMORY_BYTES};
use walrus::ir::{BinaryOp, Call, InstrSeqId, Loop, Value, VisitorMut, dfs_pre_order_mut};
use walrus::{ConstExpr, FunctionBuilder, FunctionId, Module, ValType};

/// Stay inside WebAssembly for most iterations. A loop that never calls WASI must still stop.
fn counter(module: &mut Module) -> FunctionId {
    const INTERVAL: i32 = 65_536;
    let ty = module.types.add(&[], &[]);
    let (check, _) = module.add_import_func("host", "check", ty);
    let initial = ConstExpr::Value(Value::I32(INTERVAL));
    let left = module.globals.add_local(ValType::I32, true, false, initial);
    let mut count = FunctionBuilder::new(&mut module.types, &[], &[]);
    count
        .func_body()
        .global_get(left)
        .i32_const(1)
        .binop(BinaryOp::I32Sub)
        .global_set(left)
        .global_get(left)
        .i32_const(0)
        .binop(BinaryOp::I32Eq)
        .if_else(
            None,
            |expired| {
                expired.i32_const(INTERVAL).global_set(left).call(check);
            },
            |_| {},
        );
    count.finish(Vec::new(), &mut module.funcs)
}

#[derive(Default)]
struct Loops(Vec<InstrSeqId>);

impl VisitorMut for Loops {
    fn visit_loop_mut(&mut self, body: &mut Loop) {
        self.0.push(body.seq);
    }
}

fn limit(module: &mut Module) -> Result<(), &'static str> {
    if module.memories.len() != 1 {
        return Err("CPython must have a single memory.");
    }
    let memory = module.memories.iter_mut().next().ok_or("Missing memory.")?;
    memory.maximum = Some((MEMORY_BYTES / 65_536) as u64);
    let func = counter(module);
    for (_, body) in module.funcs.iter_local_mut() {
        let mut loops = Loops::default();
        dfs_pre_order_mut(&mut loops, body, body.entry_block());
        for id in loops.0 {
            body.block_mut(id)
                .instrs
                .insert(0, (Call { func }.into(), Default::default()));
        }
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let directory = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("Name the Python directory.")?,
    );
    let mut wasm = Vec::new();
    GzDecoder::new(INTERPRETER).read_to_end(&mut wasm)?;
    let mut module = Module::from_buffer(&wasm)?;
    limit(&mut module)?;
    let mut packed = GzEncoder::new(Vec::new(), Compression::best());
    packed.write_all(&module.emit_wasm())?;
    std::fs::create_dir_all(&directory)?;
    std::fs::write(directory.join("python.wasm.gz"), packed.finish()?)?;
    std::fs::write(directory.join("library.zip"), LIBRARY)?;
    std::fs::write(directory.join("run.js"), include_str!("../web/run.js"))?;
    std::fs::write(
        directory.join("notices.txt.gz"),
        include_bytes!("../assets/notices.txt.gz"),
    )?;
    let mut size = 0;
    for file in ["python.wasm.gz", "library.zip", "wasi_bg.wasm"] {
        size += directory.join(file).metadata()?.len();
    }
    std::fs::write(directory.join("size.json"), size.to_string())?;
    Ok(())
}

#[test]
fn a_loop_without_system_calls_still_stops() -> Result<(), Box<dyn std::error::Error>> {
    let mut module = Module::default();
    let memory = module.memories.add_local(false, false, 1, None, None);
    module.exports.add("memory", memory);
    let mut spin = FunctionBuilder::new(&mut module.types, &[], &[]);
    spin.func_body().loop_(None, |body| {
        body.br(body.id());
    });
    let spin = spin.finish(Vec::new(), &mut module.funcs);
    module.exports.add("spin", spin);
    limit(&mut module)?;

    // Fuel keeps the test finite even if the check stops being inserted.
    let mut config = wasmi::Config::default();
    config.consume_fuel(true);
    let engine = wasmi::Engine::new(&config);
    let module = wasmi::Module::new(&engine, module.emit_wasm())?;
    let mut linker = wasmi::Linker::new(&engine);
    linker.func_wrap("host", "check", || {
        Err::<(), _>(wasmi::Error::new("deadline"))
    })?;
    let mut store = wasmi::Store::new(&engine, ());
    store.set_fuel(10_000_000)?;
    let instance = linker.instantiate_and_start(&mut store, &module)?;
    let memory = instance
        .get_memory(&store, "memory")
        .ok_or("Missing memory.")?;
    assert_eq!(memory.ty(&store).maximum(), Some(2048));
    let spin = instance.get_typed_func::<(), ()>(&store, "spin")?;
    let error = spin.call(&mut store, ()).expect_err("A loop must stop.");
    assert_eq!(error.to_string(), "deadline");
    Ok(())
}
