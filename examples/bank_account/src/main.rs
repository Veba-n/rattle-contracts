use example_bank_account::Account;

fn main() {
    let mut acct = Account::new(100, 500).expect("valid account");
    acct.deposit(50).expect("deposit ok");
    acct.withdraw(40).expect("withdraw ok");
    assert_eq!(acct.balance(), 110);
    assert_eq!(acct.credit_limit(), 500);
    assert!(acct.withdraw(999).is_err());
    assert_eq!(acct.balance(), 110);
}
