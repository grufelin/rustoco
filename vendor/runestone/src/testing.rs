//! In-process driver for stateless AppSpec constructors.
use rune::{AppSpec, Env, Runtime};

pub fn runtime<S: 'static>(spec: AppSpec<S>, env: Env) -> Runtime<S> {
    let mut rt = Runtime::new((spec.init)(), spec.view, spec.size, env);
    for font in spec.fonts {
        rt.add_static_font(font);
    }
    if let Some(setup) = spec.setup {
        setup(&mut rt.state, std::sync::Arc::new(|| {}));
    }
    rt.set_font_families(spec.families.0, spec.families.1);
    rt.on_key = spec.on_key;
    rt.poll = spec.poll;
    rt.frame(0.);
    rt
}

pub fn click<S: 'static>(rt: &mut Runtime<S>, key: &str) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("missing target {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    advance(rt, 0.25);
}

pub fn advance<S: 'static>(rt: &mut Runtime<S>, seconds: f64) {
    for _ in 0..(seconds * 60.).ceil() as usize {
        rt.frame(1. / 60.);
    }
}
