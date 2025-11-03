use std::{
    collections::HashMap, future::Future, pin::Pin, sync::{
        Arc, LazyLock, atomic::{AtomicBool, AtomicUsize, Ordering}
    }, task::{Context, Poll, Waker}
};

use rocket::{State, futures::{SinkExt, stream::SplitSink}, get, tokio::{sync::Mutex, task::block_in_place}};
use rocket_dyn_templates::{context, Template};
use ws::{Message, WebSocket, stream::DuplexStream};
use rocket::tokio::{
    sync::RwLock,
    task, select
};
use rocket::futures::{FutureExt, StreamExt};
use rocket::serde::{Serialize, json::Json};

static CLIENT_COUNTER: AtomicUsize = AtomicUsize::new(0);
pub static WAKER_CENTRAL: LazyLock<WakerCentral> = LazyLock::new(|| {
    WakerCentral(std::sync::Mutex::new(HashMap::new()))
});

#[get("/subscribe?<room_num>")]
pub async fn subscribe(ws: WebSocket, clients: &State<Clients>, room_num: usize) -> ws::Channel<'_> {
    let clients = (*clients).clone();

    ws.channel(move |stream| { Box::pin(async move {
        let (ws_sender, mut ws_receiver) = stream.split();
        let client_id = CLIENT_COUNTER.fetch_add(1, Ordering::Relaxed);
        clients.register(room_num, ws_sender, client_id).await;

        let inbound = task::spawn(async move {
            let mut should_close_fut = ShouldCloseAsync {
                client_id
            }.fuse();

            loop {
                select! {
                    biased;
                    _ = &mut should_close_fut => break,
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

pub static GLOBAL_SHUTDOWN_SIGNAL: AtomicBool = AtomicBool::new(false);

struct ShouldCloseAsync{
    client_id: usize
}

impl Future for ShouldCloseAsync {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        WAKER_CENTRAL.add_waker(self.client_id, cx.waker());

        if GLOBAL_SHUTDOWN_SIGNAL.load(Ordering::Acquire) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

pub struct WakerCentral(std::sync::Mutex<HashMap<usize, Waker>>);

impl WakerCentral {
    fn add_waker(&self, client_id: usize, waker_to_register: &Waker) {
        let mut wakers = self.0.lock().unwrap();

        if let Some(waker) = wakers.get_mut(&client_id) {
            waker.clone_from(waker_to_register);
        } else {
            wakers.insert(client_id, waker_to_register.clone());
        }
    }

    pub async fn close_connections(&self) {
        let mut wakers_hashmap = block_in_place(|| {
            self.0.lock()
        }).unwrap();

        for (_, waker) in wakers_hashmap.drain() {
            waker.wake();
        }
    }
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

    async fn send_message(&self, room: usize, message: String) {
        for client in &mut self.rooms.read().await.get(&room).unwrap().lock().await.clients {
            client.client_tx.send(Message::Text(message.clone())).await.unwrap()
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