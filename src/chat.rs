use std::{
    collections::HashMap, sync::{
        Arc, atomic::{AtomicUsize, Ordering}
    }
};

use rocket::{State, futures::{SinkExt, stream::SplitSink}, get, tokio::sync::Mutex};
use rocket_dyn_templates::{context, Template};
use ws::{Message, WebSocket, stream::DuplexStream};
use rocket::tokio::{
    sync::{RwLock, watch},
    task, select
};
use rocket::futures::StreamExt;
use rocket::serde::{Serialize, json::Json};

static CLIENT_COUNTER: AtomicUsize = AtomicUsize::new(0);

pub struct ShutdownBroadcast {
    pub sender: watch::Sender<bool>,
    receiver: watch::Receiver<bool>
}

impl ShutdownBroadcast {
    pub fn new() -> Self {
        let (sender, receiver) = watch::channel(false);
        Self { sender, receiver }
    }
}

#[get("/subscribe?<room_num>")]
pub async fn subscribe<'ch>(ws: WebSocket, clients: &State<Clients>, shutdown_broadcast: &State<ShutdownBroadcast>, room_num: usize) -> ws::Channel<'ch> {
    let clients = (*clients).clone();
    let mut shutdown_receiver = shutdown_broadcast.receiver.clone();
    shutdown_receiver.mark_unchanged();

    ws.channel(move |stream| { Box::pin(async move {
        let (ws_sender, mut ws_receiver) = stream.split();
        let client_id = CLIENT_COUNTER.fetch_add(1, Ordering::Relaxed);
        clients.register(room_num, ws_sender, client_id).await;

        let inbound = task::spawn(async move {
            loop {
                select! {
                    biased;
                    msg = shutdown_receiver.changed() => {
                        if msg.is_err() {
                            break;
                        }
                        if *shutdown_receiver.borrow() {
                            break;
                        }
                    },
                    optmsg = ws_receiver.next() => {
                        match optmsg {
                            Some(opterrmsg) => {
                                match opterrmsg {
                                    Ok(msg) => {
                                        match msg {
                                            Message::Text(msgstr) => {
                                                clients.send_message(room_num, msgstr).await;
                                            }
                                            Message::Close(_close_event) => {
                                                break
                                            }
                                            _ => ()
                                        }
                                    }
                                    Err(_errmsg) => {
                                        break
                                    }
                                }
                            }
                            None => {
                                break
                            }
                        }
                    }
                }
            }
        });

        let _ = inbound.await;

        Ok(())
    })})
}

#[get("/")]
pub fn accueil_chat() -> Template {
    Template::render("chat", context! {})
}

#[get("/rooms")]
pub async fn get_rooms(rooms: &State<Clients>) -> Json<Vec<RoomDetails>> {
    let mut rooms_details = Vec::new();
    
    for (room_id, room) in rooms.rooms.read().await.iter() {
        rooms_details.push(RoomDetails { id: *room_id, num_clients: room.lock().await.clients.len() });
    }

    Json(rooms_details)
}

#[derive(Serialize)]
#[serde(crate = "rocket::serde")]
pub struct RoomDetails {
    id: usize,
    num_clients: usize
}

#[derive(Clone)]
pub struct Clients {
    rooms: Arc<RwLock<HashMap<usize, Mutex<Room>>>>
}

impl Clients {
    pub fn new() -> Self {
        Self {
            rooms: Arc::new(RwLock::new(HashMap::new()))
        }
    }

    async fn register(&self, room: usize, client_tx: SplitSink<DuplexStream, Message>, client_id: usize) {
        let client_socket = ClientSocket { client_id, client_tx };

        if let Some(room) = self.rooms.read().await.get(&room) {
            room.lock().await.clients.push(client_socket);
        } else {
            self.rooms.write().await.insert(room, Mutex::new(Room { clients: vec![client_socket] }));
        }
    }

    async fn send_message(&self, room_id: usize, message: String) {
        let mut disconnected_clients = Vec::new();
        for client in &mut self.rooms.read().await.get(&room_id).unwrap().lock().await.clients {
            if let Err(errmsg) = client.client_tx.send(Message::Text(message.clone())).await {
                if matches!(errmsg, ws::result::Error::ConnectionClosed) {
                    disconnected_clients.push(client.client_id);
                }
            }
        }

        if !disconnected_clients.is_empty() {
            let rooms_guard = self.rooms.read().await;
            let mut room = rooms_guard.get(&room_id).unwrap().lock().await;
            for disconnected_client in disconnected_clients {
                let idx = room.clients
                    .iter()
                    .enumerate()
                    .find_map(|(idx, client)|
                        if client.client_id == disconnected_client { Some(idx) } else { None }
                    );

                if let Some(idx) = idx {
                    room.clients.swap_remove(idx);
                }
            }
        }
    }
}

struct Room {
    clients: Vec<ClientSocket>
}

struct ClientSocket {
    client_id: usize,
    client_tx: SplitSink<DuplexStream, Message>
}

/*trait AsyncMap<F, U, T>
where F: AsyncFnOnce(T) -> U {
    type Output;
    async fn async_map(self, map: F) -> Self::Output;
}

impl <F, U, T> AsyncMap<F, U, T> for Option<T>
where F: AsyncFnOnce(T) -> U {
    type Output = Option<U>;
    async fn async_map(self, map: F) -> Self::Output {
        match self {
            Some(val) => Some(map(val).await),
            None => None
        }
    }
}*/