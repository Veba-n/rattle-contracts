use rattle_contracts::prelude::*;

async fn helper() -> bool {
    true
}

#[ensures(helper().await)]
async fn bad() {}

fn main() {}
