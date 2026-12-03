//! The smallest Laravel Rust app with collaborative editing: one page and
//! one shared document. Nobody signs in, so anyone who can open the page can
//! edit. `examples/demo` is the version with sign-in, posts and a policy.

use std::process::ExitCode;

use laravel::Application;
use laravel::prelude::*;
use yrby_laravel::YrbyServiceProvider;

fn main() -> ExitCode {
    Application::configure()
        // Adds yrby's two tables to `migrate`.
        .with_providers(|providers| {
            providers.add(YrbyServiceProvider);
        })
        .with_routing(|routing, _| {
            routing.web(|route: &mut Router| {
                // The page with the editor: resources/views/pad.html.
                route.view("/", "pad");
                // The document. The editor posts each change here. yrby
                // saves it, then sends it to everyone else through Reverb.
                route.post("/pad", |request: Request| async move {
                    yrby_laravel::document("pad").sync(&request).await
                });
            });
        })
        .run()
}
