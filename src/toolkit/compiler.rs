//! Runs compiler.mjs, which checks the source of a widget and makes its package. That needs
//! TypeScript, which is downloaded when it's first used. None of the widget's code is run.

use super::source;
use crate::http;
use crate::start::catalog::sha256;
use rquickjs::{CatchResultExt, Context, Ctx, Function, Module, Object, Runtime, TypedArray};
use std::path::{Path, PathBuf};
use windows::Security::Cryptography::CryptographicBuffer;

const VERSION: &str = "5.9.3";
const CHECKSUM: &str = "10e108c9cf7d5f2879053dff18515fb405abf2ccef63eaaf017d9c571687a1d3";
/// What TypeScript needs for going through deeply nested code. The thread has to have more.
const STACK: usize = 200 << 20;
pub const THREAD_STACK: usize = 256 << 20;
const MEMORY: usize = 1 << 30;
pub const ABOUT: &str = "TypeScript 5.9.3, about 4 MB, from npmjs.org";
pub const TYPES: &str = include_str!("driftglass.d.ts");
/// Where the compiler thinks that it is. Nothing can be there.
const OWN: &str = "?:/driftglass";

fn folder() -> PathBuf {
    if let Some(folder) = std::env::var_os("DRIFTGLASS_TYPESCRIPT") {
        return folder.into();
    }
    let home = std::env::var_os("LOCALAPPDATA").unwrap_or_default();
    PathBuf::from(home).join("Driftglass\\toolkit").join(format!("typescript-{VERSION}"))
}

pub fn is_there() -> bool {
    folder().join("lib\\typescript.js").is_file()
}

pub fn download() -> Result<(), String> {
    let address = format!("https://registry.npmjs.org/typescript/-/typescript-{VERSION}.tgz");
    let packed = http::download(&address, 20 << 20).map_err(|error| format!("The download failed: {}", error.message()))?;
    if sha256(&packed).map_err(|error| error.message())? != CHECKSUM {
        return Err("The download isn’t what it should be, so it wasn’t used.".into());
    }
    // Under another name until all of it is there.
    let (folder, unfinished) = (folder(), folder().with_extension("new"));
    let _ = std::fs::remove_dir_all(&unfinished);
    // Only what's needed: the compiler, and the types of the language itself.
    let is_needed = |name: &str| {
        let library = name.strip_prefix("lib/").filter(|name| !name.contains('/'));
        name == "LICENSE.txt" || library.is_some_and(|name| name == "typescript.js" || (name.starts_with("lib.") && name.ends_with(".d.ts")))
    };
    source::unpack(&packed, &unfinished, is_needed)?;
    std::fs::rename(unfinished, folder).map_err(|error| format!("TypeScript can’t be saved: {error}"))
}

/// Ready for any number of widgets.
pub struct Compiler {
    context: Context,
}

impl Compiler {
    pub fn load() -> Result<Self, String> {
        let show = |error: rquickjs::Error| error.to_string();
        let library = plain_path(&folder().join("lib"));
        let typescript = std::fs::read(folder().join("lib\\typescript.js")).map_err(|error| error.to_string())?;
        let runtime = Runtime::new().map_err(show)?;
        runtime.set_memory_limit(MEMORY);
        runtime.set_max_stack_size(STACK);
        // It keeps the runtime too.
        let context = Context::full(&runtime).map_err(show)?;
        context.with(|ctx| {
            let run = |code: &[u8]| ctx.eval::<(), _>(code).catch(&ctx).map_err(|error| error.to_string());
            ctx.globals().set("host", host(&ctx, &library).map_err(show)?).map_err(show)?;
            run(include_bytes!("host.js"))?;
            run(&typescript)?;
            run(b"globalThis.ts = module.exports; ts.setSys(system);")?;
            let load = |name: &str, code: &str| {
                let module = Module::declare(ctx.clone(), name, code).catch(&ctx).map_err(|error| error.to_string())?;
                let (_, done) = module.eval().catch(&ctx).map_err(|error| error.to_string())?;
                done.finish::<()>().catch(&ctx).map_err(|error| error.to_string())
            };
            for (module, names) in [
                ("crypto", "createHash"),
                ("fs", "existsSync, readFileSync, realpathSync, statSync"),
                ("path", "dirname, join, resolve, sep"),
                ("url", "fileURLToPath"),
            ] {
                load(&format!("node:{module}"), &format!("export const {{ {names} }} = node;"))?;
            }
            load("compiler", include_str!("compiler.mjs"))?;
            load("start", "import { compile } from 'compiler'; globalThis.make = (folder) => compile(folder, ts);")
        })?;
        Ok(Self { context })
    }

    /// `widget.json` and `widget.js`, or what's wrong.
    pub fn compile(&self, folder: &Path) -> Result<(String, String), Vec<String>> {
        let one = |error: String| vec![error];
        let real = real(folder.to_string_lossy().into_owned()).ok_or_else(|| one("There is no such folder.".into()))?;
        self.context.with(|ctx| {
            let show = |error: rquickjs::Error| one(error.to_string());
            let make: Function = ctx.globals().get("make").map_err(show)?;
            let made: Object = make.call((real,)).catch(&ctx).map_err(|error| one(error.to_string().trim().into()))?;
            let errors: Vec<String> = made.get("errors").map_err(show)?;
            if !errors.is_empty() {
                return Err(errors);
            }
            let files: Object = made.get("files").map_err(show)?;
            Ok((files.get("widget.json").map_err(show)?, files.get("widget.js").map_err(show)?))
        })
    }
}

/// With what Windows does for it. It can only look at files.
fn host<'js>(ctx: &Ctx<'js>, library: &str) -> rquickjs::Result<Object<'js>> {
    let host = Object::new(ctx.clone())?;
    host.set("own", OWN)?;
    host.set("library", library)?;
    host.set("kind", Function::new(ctx.clone(), kind)?)?;
    host.set("text", Function::new(ctx.clone(), text)?)?;
    host.set("bytes", Function::new(ctx.clone(), bytes)?)?;
    host.set("real", Function::new(ctx.clone(), real)?)?;
    host.set("length", Function::new(ctx.clone(), |path: String| std::fs::metadata(path).map_or(0.0, |data| data.len() as f64))?)?;
    host.set("size_of", Function::new(ctx.clone(), |text: String| text.len() as f64)?)?;
    host.set("sha256", Function::new(ctx.clone(), |text: String| sha256(text.as_bytes()).unwrap_or_default())?)?;
    host.set("base64", Function::new(ctx.clone(), base64)?)?;
    Ok(host)
}

fn kind(path: String) -> &'static str {
    match std::fs::metadata(path) {
        Ok(data) if data.is_dir() => "folder",
        Ok(_) => "file",
        Err(_) => "",
    }
}

fn text(path: String) -> Option<String> {
    if path == format!("{OWN}/driftglass.d.ts") {
        return Some(TYPES.into());
    }
    Some(String::from_utf8_lossy(&std::fs::read(path).ok()?).into_owned())
}

fn bytes<'js>(ctx: Ctx<'js>, path: String) -> Option<TypedArray<'js, u8>> {
    TypedArray::new(ctx, std::fs::read(path).ok()?).ok()
}

/// Where it really is, if there are links in it.
fn real(path: String) -> Option<String> {
    Some(plain_path(&std::fs::canonicalize(path).ok()?))
}

fn base64(data: TypedArray<'_, u8>) -> String {
    // No script runs while this has the bytes, so they stay where they are.
    let bytes = unsafe { data.as_bytes() }.unwrap_or_default();
    let buffer = CryptographicBuffer::CreateFromByteArray(bytes);
    buffer.and_then(|buffer| CryptographicBuffer::EncodeToBase64String(&buffer)).unwrap_or_default().to_string()
}

/// Without what Windows puts in front of it, and as TypeScript writes them.
fn plain_path(path: &Path) -> String {
    let path = path.to_string_lossy();
    let path = match path.strip_prefix(r"\\?\UNC\") {
        Some(share) => format!(r"\\{share}"),
        None => path.strip_prefix(r"\\?\").unwrap_or(&path).to_string(),
    };
    path.replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same as what's in the repository, which the tests of compiler.mjs make with Node.js.
    #[test]
    #[ignore = "needs TypeScript: driftglass --widget setup"]
    fn makes_the_same_as_node() {
        let work = || {
            let compiler = Compiler::load().unwrap();
            let root = Path::new(env!("CARGO_MANIFEST_DIR"));
            for name in ["clock", "snake", "usage", "weather"] {
                let folder = root.join("widgets").join(name);
                let (manifest, script) = compiler.compile(&folder).unwrap();
                let built = |file: &str| std::fs::read_to_string(folder.join("build").join(file)).unwrap().replace("\r\n", "\n");
                assert!(manifest == built("widget.json") && script == built("widget.js"), "{name}");
            }
            let folder = std::env::temp_dir().join(format!("driftglass-compiler-{}", std::process::id()));
            std::fs::create_dir_all(&folder).unwrap();
            let image = root.join("docs/timer.png");
            std::fs::copy(&image, folder.join("a.png")).unwrap();
            let widget = |more: &str| {
                let text = format!(
                    "import {{ image, widget }} from \"driftglass\";\nimport a from \"./a.png\";\n{more}\nexport default widget({{ id: \"a\", title: \"A\", description: \"é\", version: \"1.0\", size: \"small\", needs: {{}}, view: () => image(a) }});"
                );
                std::fs::write(folder.join("widget.ts"), text).unwrap();
                compiler.compile(&folder)
            };
            let (manifest, _) = widget("").unwrap();
            let data = CryptographicBuffer::CreateFromByteArray(&std::fs::read(image).unwrap()).unwrap();
            let data = CryptographicBuffer::EncodeToBase64String(&data).unwrap().to_string();
            assert!(manifest.contains(&data));
            let errors = widget("export const b: any = 5;").unwrap_err();
            assert!(errors.len() == 1 && errors[0].starts_with("widget.ts:3:17 “any”"), "{errors:?}");
            std::fs::write(folder.join("a.png"), b"\x89PNG\r\n\x1a\n").unwrap();
            assert!(widget("").unwrap_err()[0].contains("isn’t an image"));
            std::fs::remove_dir_all(&folder).unwrap();
        };
        std::thread::Builder::new().stack_size(THREAD_STACK).spawn(work).unwrap().join().unwrap();
    }
}
