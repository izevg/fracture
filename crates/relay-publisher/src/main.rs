use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;
use tokio::net::TcpListener;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("relay-publisher: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), relay_publisher::Error> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let check = match args.as_slice() {
        [] => false,
        [arg] if arg == "--check" => true,
        [arg, file] if arg == "--describe-subscription" => {
            let file =
                fs::File::open(file).map_err(|_| relay_publisher::Error::SubscriptionInput)?;
            return relay_publisher::describe_subscription(file, std::io::stdout().lock());
        }
        _ => return Err(relay_publisher::Error::Config),
    };
    let directory = std::env::var_os("CREDENTIALS_DIRECTORY")
        .map(PathBuf::from)
        .ok_or(relay_publisher::Error::Config)?;
    let config =
        fs::read(directory.join("publisher.json")).map_err(|_| relay_publisher::Error::Config)?;
    let key =
        fs::read(directory.join("ticket-key")).map_err(|_| relay_publisher::Error::TicketKey)?;
    let listen = relay_publisher::validate(&config, &key)?;
    if check {
        return Ok(());
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(async move {
            let listener = TcpListener::bind(listen).await?;
            relay_publisher::serve(listener, &config, &key).await
        })
}
