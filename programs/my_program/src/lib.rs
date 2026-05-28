use anchor_lang::prelude::*;
use anchor_spl::token::{self, Mint, Token, TokenAccount, Transfer};

declare_id!("11111111111111111111111111111111");

#[program]
pub mod my_program {
    use super::*;

    pub fn initialize_pool(ctx: Context<InitializePool>, reward_rate: u64) -> Result<()> {
        let pool = &mut ctx.accounts.pool;
        pool.admin = ctx.accounts.admin.key();
        pool.mint = ctx.accounts.mint.key();
        pool.vault = ctx.accounts.vault.key();
        pool.reward_rate = reward_rate;
        pool.total_shares = 0;
        pool.paused = false;
        pool.bump = ctx.bumps.pool;
        Ok(())
    }

    pub fn deposit(ctx: Context<Deposit>, amount: u64) -> Result<()> {
        require!(!ctx.accounts.pool.paused, MyError::Paused);
        require!(amount > 0, MyError::ZeroAmount);

        let cpi_ctx = CpiContext::new(
            ctx.accounts.token_program.to_account_info(),
            Transfer {
                from: ctx.accounts.user_token.to_account_info(),
                to: ctx.accounts.vault.to_account_info(),
                authority: ctx.accounts.owner.to_account_info(),
            },
        );
        token::transfer(cpi_ctx, amount)?;

        let vault_balance = ctx.accounts.vault.amount;
        let total_shares = ctx.accounts.pool.total_shares;
        let shares_to_mint = if total_shares == 0 || vault_balance == 0 {
            amount
        } else {
            (amount as u128)
                .checked_mul(total_shares as u128)
                .ok_or(MyError::MathOverflow)?
                .checked_div(vault_balance as u128)
                .ok_or(MyError::MathOverflow)? as u64
        };

        let clock = Clock::get()?;
        let position = &mut ctx.accounts.position;
        position.owner = ctx.accounts.owner.key();
        position.pool = ctx.accounts.pool.key();
        position.shares = position
            .shares
            .checked_add(shares_to_mint)
            .ok_or(MyError::MathOverflow)?;
        position.last_claim_ts = clock.unix_timestamp;
        position.bump = ctx.bumps.position;

        let pool = &mut ctx.accounts.pool;
        pool.total_shares = pool
            .total_shares
            .checked_add(shares_to_mint)
            .ok_or(MyError::MathOverflow)?;

        Ok(())
    }

    pub fn withdraw(ctx: Context<Withdraw>, shares: u64) -> Result<()> {
        require!(!ctx.accounts.pool.paused, MyError::Paused);
        require!(shares > 0, MyError::ZeroAmount);
        require!(
            shares <= ctx.accounts.position.shares,
            MyError::InsufficientShares
        );
        require_keys_eq!(
            ctx.accounts.position.owner,
            ctx.accounts.owner.key(),
            MyError::Unauthorized
        );

        let vault_balance = ctx.accounts.vault.amount;
        let total_shares = ctx.accounts.pool.total_shares;
        let amount = (shares as u128)
            .checked_mul(vault_balance as u128)
            .ok_or(MyError::MathOverflow)?
            .checked_div(total_shares as u128)
            .ok_or(MyError::MathOverflow)? as u64;

        let fee = amount / 100;
        let net = amount.checked_sub(fee).ok_or(MyError::MathOverflow)?;

        let mint_key = ctx.accounts.pool.mint;
        let bump = ctx.accounts.pool.bump;
        let seeds: &[&[u8]] = &[b"pool", mint_key.as_ref(), &[bump]];
        let signer = &[seeds];

        let cpi_ctx = CpiContext::new_with_signer(
            ctx.accounts.token_program.to_account_info(),
            Transfer {
                from: ctx.accounts.vault.to_account_info(),
                to: ctx.accounts.user_token.to_account_info(),
                authority: ctx.accounts.pool.to_account_info(),
            },
            signer,
        );
        token::transfer(cpi_ctx, net)?;

        if fee > 0 {
            let cpi_ctx = CpiContext::new_with_signer(
                ctx.accounts.token_program.to_account_info(),
                Transfer {
                    from: ctx.accounts.vault.to_account_info(),
                    to: ctx.accounts.fee_vault.to_account_info(),
                    authority: ctx.accounts.pool.to_account_info(),
                },
                signer,
            );
            token::transfer(cpi_ctx, fee)?;
        }

        let position = &mut ctx.accounts.position;
        position.shares = position
            .shares
            .checked_sub(shares)
            .ok_or(MyError::MathOverflow)?;
        let pool = &mut ctx.accounts.pool;
        pool.total_shares = pool
            .total_shares
            .checked_sub(shares)
            .ok_or(MyError::MathOverflow)?;

        Ok(())
    }

    pub fn claim_rewards(ctx: Context<ClaimRewards>) -> Result<()> {
        require!(!ctx.accounts.pool.paused, MyError::Paused);
        require_keys_eq!(
            ctx.accounts.position.owner,
            ctx.accounts.owner.key(),
            MyError::Unauthorized
        );

        let clock = Clock::get()?;
        let elapsed = clock
            .unix_timestamp
            .checked_sub(ctx.accounts.position.last_claim_ts)
            .ok_or(MyError::MathOverflow)? as u64;
        let reward = (ctx.accounts.position.shares as u128)
            .checked_mul(ctx.accounts.pool.reward_rate as u128)
            .ok_or(MyError::MathOverflow)?
            .checked_mul(elapsed as u128)
            .ok_or(MyError::MathOverflow)?
            .checked_div(1_000_000)
            .ok_or(MyError::MathOverflow)? as u64;

        if reward > 0 {
            let mint_key = ctx.accounts.pool.mint;
            let bump = ctx.accounts.pool.bump;
            let seeds: &[&[u8]] = &[b"pool", mint_key.as_ref(), &[bump]];
            let signer = &[seeds];
            let cpi_ctx = CpiContext::new_with_signer(
                ctx.accounts.token_program.to_account_info(),
                Transfer {
                    from: ctx.accounts.rewards_vault.to_account_info(),
                    to: ctx.accounts.user_token.to_account_info(),
                    authority: ctx.accounts.pool.to_account_info(),
                },
                signer,
            );
            token::transfer(cpi_ctx, reward)?;
        }

        let position = &mut ctx.accounts.position;
        position.last_claim_ts = clock.unix_timestamp;
        Ok(())
    }

    pub fn update_pool_config(
        ctx: Context<UpdatePoolConfig>,
        new_reward_rate: u64,
    ) -> Result<()> {
        require_keys_eq!(
            ctx.accounts.pool.admin,
            ctx.accounts.admin.key(),
            MyError::Unauthorized
        );
        let pool = &mut ctx.accounts.pool;
        pool.reward_rate = new_reward_rate;
        Ok(())
    }

    pub fn close_position(ctx: Context<ClosePosition>) -> Result<()> {
        require_keys_eq!(
            ctx.accounts.position.owner,
            ctx.accounts.owner.key(),
            MyError::Unauthorized
        );
        require!(
            ctx.accounts.position.shares == 0,
            MyError::NonEmptyPosition
        );

        let position_info = ctx.accounts.position.to_account_info();
        let owner_info = ctx.accounts.owner.to_account_info();
        let lamports = position_info.lamports();
        **position_info.try_borrow_mut_lamports()? = 0;
        **owner_info.try_borrow_mut_lamports()? = owner_info
            .lamports()
            .checked_add(lamports)
            .ok_or(MyError::MathOverflow)?;

        Ok(())
    }

    pub fn transfer_admin(ctx: Context<TransferAdmin>, new_admin: Pubkey) -> Result<()> {
        require_keys_eq!(
            ctx.accounts.pool.admin,
            ctx.accounts.admin.key(),
            MyError::Unauthorized
        );
        let pool = &mut ctx.accounts.pool;
        pool.admin = new_admin;
        Ok(())
    }

    pub fn emergency_pause(ctx: Context<EmergencyPause>, paused: bool) -> Result<()> {
        require_keys_eq!(
            ctx.accounts.pool.admin,
            ctx.accounts.admin.key(),
            MyError::Unauthorized
        );
        let pool = &mut ctx.accounts.pool;
        pool.paused = paused;
        Ok(())
    }
}

#[derive(Accounts)]
pub struct InitializePool<'info> {
    #[account(
        init,
        payer = admin,
        space = 8 + Pool::LEN,
        seeds = [b"pool", mint.key().as_ref()],
        bump,
    )]
    pub pool: Account<'info, Pool>,
    pub mint: Account<'info, Mint>,
    #[account(
        init,
        payer = admin,
        token::mint = mint,
        token::authority = pool,
        seeds = [b"vault", pool.key().as_ref()],
        bump,
    )]
    pub vault: Account<'info, TokenAccount>,
    #[account(mut)]
    pub admin: Signer<'info>,
    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
    pub rent: Sysvar<'info, Rent>,
}

#[derive(Accounts)]
pub struct Deposit<'info> {
    #[account(mut)]
    pub pool: Account<'info, Pool>,
    #[account(
        init_if_needed,
        payer = owner,
        space = 8 + UserPosition::LEN,
        seeds = [b"position", pool.key().as_ref()],
        bump,
    )]
    pub position: Account<'info, UserPosition>,
    #[account(mut)]
    pub vault: Account<'info, TokenAccount>,
    #[account(mut)]
    pub user_token: Account<'info, TokenAccount>,
    #[account(mut)]
    pub owner: Signer<'info>,
    pub token_program: Program<'info, Token>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct Withdraw<'info> {
    #[account(mut)]
    pub pool: Account<'info, Pool>,
    #[account(mut)]
    pub position: Account<'info, UserPosition>,
    #[account(mut)]
    pub vault: Account<'info, TokenAccount>,
    #[account(mut)]
    pub user_token: Account<'info, TokenAccount>,
    #[account(mut)]
    pub fee_vault: Account<'info, TokenAccount>,
    pub owner: Signer<'info>,
    /// CHECK: SPL token program
    pub token_program: AccountInfo<'info>,
}

#[derive(Accounts)]
pub struct ClaimRewards<'info> {
    #[account(mut)]
    pub pool: Account<'info, Pool>,
    #[account(mut)]
    pub position: Account<'info, UserPosition>,
    #[account(mut)]
    pub rewards_vault: Account<'info, TokenAccount>,
    #[account(mut)]
    pub user_token: Account<'info, TokenAccount>,
    pub owner: Signer<'info>,
    pub token_program: Program<'info, Token>,
}

#[derive(Accounts)]
pub struct UpdatePoolConfig<'info> {
    #[account(mut)]
    pub pool: Account<'info, Pool>,
    /// CHECK: pool admin authority
    pub admin: UncheckedAccount<'info>,
}

#[derive(Accounts)]
pub struct ClosePosition<'info> {
    #[account(mut)]
    pub position: Account<'info, UserPosition>,
    #[account(mut)]
    pub owner: Signer<'info>,
}

#[derive(Accounts)]
pub struct TransferAdmin<'info> {
    #[account(mut)]
    pub pool: Account<'info, Pool>,
    pub admin: Signer<'info>,
}

#[derive(Accounts)]
pub struct EmergencyPause<'info> {
    #[account(mut)]
    pub pool: Account<'info, Pool>,
    pub admin: Signer<'info>,
}

#[account]
pub struct Pool {
    pub admin: Pubkey,
    pub mint: Pubkey,
    pub vault: Pubkey,
    pub reward_rate: u64,
    pub total_shares: u64,
    pub paused: bool,
    pub bump: u8,
}

impl Pool {
    pub const LEN: usize = 32 + 32 + 32 + 8 + 8 + 1 + 1;
}

#[account]
pub struct UserPosition {
    pub owner: Pubkey,
    pub pool: Pubkey,
    pub shares: u64,
    pub last_claim_ts: i64,
    pub bump: u8,
}

impl UserPosition {
    pub const LEN: usize = 32 + 32 + 8 + 8 + 1;
}

#[error_code]
pub enum MyError {
    #[msg("Operation requires authorization")]
    Unauthorized,
    #[msg("Pool is paused")]
    Paused,
    #[msg("Amount must be greater than zero")]
    ZeroAmount,
    #[msg("Insufficient shares")]
    InsufficientShares,
    #[msg("Position is not empty")]
    NonEmptyPosition,
    #[msg("Math overflow")]
    MathOverflow,
}
