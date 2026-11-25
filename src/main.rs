use rocket::{
    fairing::AdHoc, fs::{FileServer, relative}, get, launch, response::Redirect, routes, uri
};
use ws::WebSocket;
use rocket_dyn_templates::{Template, Templating, context};

mod chat;

#[launch]
fn rocket() -> _ {
    rocket::build()
        .mount("/", routes![accueil, ws_echo, favicon])
        .mount("/static", FileServer::from(relative!("static")))
        .mount("/chat", routes![chat::subscribe, chat::accueil_chat, chat::get_rooms])
        .attach(Templating::new())
        .attach(AdHoc::on_shutdown("Chat shutdown", |rocket| Box::pin(async move {
            if let Some(channel) = rocket.state::<chat::ShutdownBroadcast>() {
                if channel.sender.send(true).is_err() {
                    println!("No client connected");
                }
            }
        })))
        .manage(chat::Clients::new())
        .manage(chat::ShutdownBroadcast::new())
}

#[get("/?<name>")]
fn accueil(name: &str) -> Template {
    Template::render(
        "accueil.html",
        context! {
            name: name
        }
    )
}

#[get("/echo")]
fn ws_echo(ws: WebSocket) -> ws::Stream!['static] {
    ws::Stream! { ws =>
        for await msg in ws {
            yield msg?;
        }
    }
}

#[get("/favicon.ico")]
fn favicon() -> Redirect { Redirect::permanent(uri!("/static/favicon.ico")) }
