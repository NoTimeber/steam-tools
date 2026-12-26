//! 用匿名身份连一次 Steam,不登录任何账号:`cargo run -p steam --example probe`

#[tokio::main]
async fn main() {
    match steam::cm::probe_anonymous().await {
        Ok(probe) => println!("{probe:?}"),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}
