use rattle_contracts::prelude::*;

#[derive(Debug, Clone, PartialEq, Eq)]
#[invariant(self.balance <= self.credit_limit)]
pub struct Account {
    balance: u64,
    credit_limit: u64,
}

#[invariant]
impl Account {
    #[contract(
        requires(credit_limit > 0, "credit limit must be positive"),
        ok_ensures(ret.as_ref().unwrap().balance == initial && ret.as_ref().unwrap().credit_limit == credit_limit),
        err_ensures(initial > credit_limit),
    )]
    pub fn new(initial: u64, credit_limit: u64) -> Result<Self, &'static str> {
        if initial > credit_limit {
            return Err("initial balance exceeds credit limit");
        }
        Ok(Self {
            balance: initial,
            credit_limit,
        })
    }

    #[contract(
        requires(amount > 0, "deposit amount must be positive"),
        ensures(ret.is_ok() => self.balance == old(self.balance) + amount),
    )]
    pub fn deposit(&mut self, amount: u64) -> Result<(), &'static str> {
        let next = self.balance.checked_add(amount).ok_or("overflow")?;
        if next > self.credit_limit {
            return Err("credit limit exceeded");
        }
        self.balance = next;
        Ok(())
    }

    #[contract(
        requires(amount > 0, "withdraw amount must be positive"),
        ok_ensures(self.balance == old(self.balance) - amount),
        err_ensures(self.balance == old(self.balance)),
    )]
    pub fn withdraw(&mut self, amount: u64) -> Result<(), &'static str> {
        if self.balance < amount {
            return Err("insufficient balance");
        }
        self.balance -= amount;
        Ok(())
    }

    #[exempt(reason = "pure field accessor guaranteed by type invariant")]
    pub fn balance(&self) -> u64 {
        self.balance
    }
}

fn main() {
    let mut acct = Account::new(100, 500).expect("valid account");
    acct.deposit(50).expect("deposit ok");
    acct.withdraw(40).expect("withdraw ok");
    assert_eq!(acct.balance(), 110);
    assert!(acct.withdraw(999).is_err());
    assert_eq!(acct.balance(), 110);
}
