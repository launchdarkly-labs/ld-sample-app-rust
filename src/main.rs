// ToggleWear Mini: a small storefront that shows how to use LaunchDarkly
// feature flags and targeting from Rust (this file) and from JavaScript
// in the browser (static/js/app.js).
//
// What to look for in this file:
//   1. Connecting to LaunchDarkly      -> main()
//   2. Building a context              -> build_context()
//   3. Evaluating a flag for a context -> get_products()
//   4. Sending a custom event          -> add_to_cart()

use launchdarkly_server_sdk::{Client, ConfigBuilder, Context, ContextBuilder};
use serde::Serialize;
use serde_json::json;
use std::collections::HashMap;
use std::env;
use std::process;
use std::sync::Arc;
use std::time::Duration;
use warp::Filter;

/// The port the site runs on.
const PORT: u16 = 3000;

// ---------------------------------------------------------------------------
// Sample data
// ---------------------------------------------------------------------------

/// The people you can "shop as". Each one becomes a LaunchDarkly context.
/// `role` and `tier` are the attributes the targeting rules look at.
#[derive(Serialize)]
struct Shopper {
    key: &'static str,
    name: &'static str,
    role: &'static str, // "shopper", "beta" or "developer"
    tier: &'static str, // "none", "gold" or "platinum"
    anonymous: bool,
}

#[rustfmt::skip]
const SHOPPERS: [Shopper; 5] = [
    Shopper { key: "guest",          name: "Guest",          role: "shopper",   tier: "none",     anonymous: true },
    Shopper { key: "alex-rivera",    name: "Alex Rivera",    role: "shopper",   tier: "gold",     anonymous: false },
    Shopper { key: "diane-whitaker", name: "Diane Whitaker", role: "shopper",   tier: "platinum", anonymous: false },
    Shopper { key: "megan-caldwell", name: "Megan Caldwell", role: "beta",      tier: "none",     anonymous: false },
    Shopper { key: "chris-donovan",  name: "Chris Donovan",  role: "developer", tier: "none",     anonymous: false },
];

struct Product {
    name: &'static str,
    price: u32, // whole US dollars
    image: &'static str,
    early_access: bool, // part of the "early access drop"
}

#[rustfmt::skip]
const PRODUCTS: [Product; 8] = [
    Product { name: "ToggleWear Hoodie",  price: 68, image: "hoodie.webp",     early_access: true },
    Product { name: "ToggleWear Tee",     price: 34, image: "tee.webp",        early_access: true },
    Product { name: "Bucket Hat",         price: 34, image: "bucket-hat.webp", early_access: true },
    Product { name: "Checkerboard Socks", price: 18, image: "socks.webp",      early_access: true },
    Product { name: "ToggleWear Cap",     price: 32, image: "cap.webp",        early_access: false },
    Product { name: "Enamel Mug Set",     price: 28, image: "mugs.webp",       early_access: false },
    Product { name: "Sticker Pack",       price: 12, image: "stickers.webp",   early_access: false },
    Product { name: "Canvas Tote",        price: 24, image: "tote.webp",       early_access: false },
];

// ---------------------------------------------------------------------------
// LaunchDarkly
// ---------------------------------------------------------------------------

/// A context tells LaunchDarkly who a flag is being evaluated for.
/// Targeting rules match on its attributes (here: `role` and `tier`).
/// The browser builds the same context in static/js/app.js.
fn build_context(shopper: &Shopper) -> Context {
    ContextBuilder::new(shopper.key)
        .kind("user")
        .name(shopper.name)
        .anonymous(shopper.anonymous)
        .set_string("role", shopper.role)
        .set_string("tier", shopper.tier)
        .build()
        .expect("Failed to build context")
}

// ---------------------------------------------------------------------------
// Routes
// ---------------------------------------------------------------------------

/// GET /api/config
/// Gives the browser what it needs to start the JavaScript SDK.
/// The client-side ID is safe to share with browsers. The SDK key is not.
fn get_config(client_side_id: String) -> impl warp::Reply {
    warp::reply::json(&json!({
        "clientSideId": client_side_id,
        "shoppers": SHOPPERS,
    }))
}

/// Finds the shopper the browser asked for. Falls back to the guest.
fn find_shopper(query: &HashMap<String, String>) -> &'static Shopper {
    SHOPPERS
        .iter()
        .find(|shopper| Some(shopper.key) == query.get("shopper").map(String::as_str))
        .unwrap_or(&SHOPPERS[0])
}

/// GET /api/products?shopper=alex-rivera
/// Evaluates the `memberPricing` flag in Rust for the chosen shopper.
fn get_products(query: HashMap<String, String>, client: Arc<Client>) -> impl warp::Reply {
    let context = build_context(find_shopper(&query));

    // Evaluate the flag. The last argument is the fallback value, used when
    // the flag does not exist or LaunchDarkly cannot be reached.
    //
    // bool_variation() gives only the value. bool_variation_detail() also
    // gives the reason for the value, such as which rule matched.
    let detail = client.bool_variation_detail(&context, "memberPricing", false);
    let member_pricing = detail.value.unwrap_or(false);

    let products: Vec<_> = PRODUCTS
        .iter()
        .map(|product| {
            // Members get 15% off, rounded to the nearest dollar.
            let member_price = if member_pricing {
                Some((product.price as f64 * 0.85).round() as u32)
            } else {
                None
            };
            json!({
                "name": product.name,
                "price": product.price,
                "memberPrice": member_price,
                "image": product.image,
                "earlyAccess": product.early_access,
            })
        })
        .collect();

    warp::reply::json(&json!({
        "memberPricing": member_pricing,
        "memberPricingReason": detail.reason,
        "products": products,
    }))
}

/// POST /api/cart?shopper=alex-rivera&product=Bucket%20Hat
/// Sends a custom event to LaunchDarkly. Metrics count these events, so
/// you can measure what a flag change does to your shoppers.
fn add_to_cart(query: HashMap<String, String>, client: Arc<Client>) -> impl warp::Reply {
    let context = build_context(find_shopper(&query));
    let product = query.get("product").cloned().unwrap_or_default();

    // "add-to-cart" is the event key. A metric in LaunchDarkly listens for
    // this key. The data is optional and can be any JSON.
    let _ = client.track_data(context, "add-to-cart", json!({ "product": product }));

    warp::reply::json(&json!({ "event": "add-to-cart", "product": product }))
}

// ---------------------------------------------------------------------------
// Start up
// ---------------------------------------------------------------------------

/// Reads a key from the environment. If the key is missing, this prints a
/// message and stops the app.
fn read_key(name: &str) -> String {
    env::var(name).unwrap_or_else(|_| {
        eprintln!(
            "{name} is not set. Add it to the .env file, or set it as an environment variable."
        );
        process::exit(1);
    })
}

#[tokio::main]
async fn main() {
    // Read LD_SDK_KEY and LD_CLIENT_KEY from a .env file, if there is one.
    dotenvy::dotenv().ok();
    let sdk_key = read_key("LD_SDK_KEY");
    let client_side_id = read_key("LD_CLIENT_KEY");

    // Connect to LaunchDarkly. Create one client and share it for the life
    // of the app. It keeps a streaming connection open, so flag changes
    // arrive within moments and every evaluation uses the latest rules.
    let config = ConfigBuilder::new(&sdk_key)
        .build()
        .expect("Config failed to build");
    let client = Arc::new(Client::build(config).expect("Client failed to build"));
    client.start_with_default_executor();

    // Wait up to 5 seconds for the first set of flag data.
    match client.wait_for_initialization(Duration::from_secs(5)).await {
        Some(true) => println!("LaunchDarkly SDK successfully initialized!"),
        _ => eprintln!("LaunchDarkly SDK failed to initialize. Flags will use fallback values."),
    }

    // Note: unlike most LaunchDarkly server SDKs, the Rust SDK does not have
    // a flag change listener yet. That is fine here: the client always holds
    // the latest flag data, so each request evaluates the current rules. The
    // browser listens for changes instead (see static/js/app.js).

    let config_route = warp::path!("api" / "config")
        .and(warp::get())
        .map(move || get_config(client_side_id.clone()));

    let client_for_route = client.clone();
    let products_route = warp::path!("api" / "products")
        .and(warp::get())
        .and(warp::query::<HashMap<String, String>>())
        .map(move |query| get_products(query, client_for_route.clone()));

    let client_for_route = client.clone();
    let cart_route = warp::path!("api" / "cart")
        .and(warp::post())
        .and(warp::query::<HashMap<String, String>>())
        .map(move |query| add_to_cart(query, client_for_route.clone()));

    // Everything else is a plain file from the static folder. The header
    // tells browsers to check for a newer copy every time, so your edits
    // always show up.
    let static_files =
        warp::fs::dir("static").with(warp::reply::with::header("cache-control", "no-cache"));

    let routes = config_route
        .or(products_route)
        .or(cart_route)
        .or(static_files);

    // Start listening. This fails if another program is using the port.
    let listener = match tokio::net::TcpListener::bind(("0.0.0.0", PORT)).await {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("Could not start the server on port {PORT}: {error}");
            process::exit(1);
        }
    };

    println!("ToggleWear Mini is running at http://localhost:{PORT}");
    tokio::select! {
        _ = warp::serve(routes).incoming(listener).run() => {}
        _ = tokio::signal::ctrl_c() => {}
    }

    // Send any analytics events that are still waiting, then disconnect.
    client.close();
    println!("Service closed successfully");
}
